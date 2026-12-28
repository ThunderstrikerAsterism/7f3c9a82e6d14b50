import { installNativeBusinessFixture } from "./native-business-fixture.mjs";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { setTimeout as pause } from "node:timers/promises";
import { chromium } from "playwright";
import ExcelJS from "exceljs";
import { auditCSS } from "./audit-css-ownership.mjs";
import { tsImport } from "tsx/esm/api";

// Browser-only native transport fixture. Keep the Rust shipment-read contract
// explicit; actual Rust projection semantics are tested in workflow.rs.
function installShipmentReadMock() {
  window.__shipmentReadCalls = [];
  window.__shipmentReadMock = (operation, payload) => {
    const {state: input} = payload;
    window.__shipmentReadCalls.push(operation);
    const shipments = input.workflow?.shipments ?? [];
    const findOrder = ship => input.orders.find(o => o.id === ship?.orderId);
    if (operation === "read_shipments") {
      if (payload.groupIds !== undefined && !Array.isArray(payload.groupIds))
        throw Error("배송 조회 묶음 목록 오류");
      return {shipments: shipments.flatMap(ship => {
        if (payload.groupIds && !payload.groupIds.includes(ship.groupId)) return [];
        const order = findOrder(ship);
        const recipient = order?.recipients.find(row => row.id === ship.recipientId);
        if (!recipient) return [];
        const settings = input.settings;
        const client = order.orderType === "RETAIL"
          ? order.clientSnapshot ?? {
              id:"",name:"반도스탠드",postcode:settings.senderPostcode ?? "",
              address:settings.senderAddress ?? "",phone:settings.senderPhone ?? "",
              mobile:settings.senderMobile ?? "",contact:"",tier:"retail",
              payment:"POSTPAID",shippingFeeExcluded:false,active:true,identifiers:"",overrides:{},
            }
          : ((order.confirmedAt || order.pricesLocked) && order.clientSnapshot)
            ? order.clientSnapshot
            : input.clients.find(client => client.id === order.clientId) ?? order.clientSnapshot ?? null;
        return [{shipmentId:ship.id,client:structuredClone(client),
          actualFreight:Object.fromEntries(["FACTORY","STORE"].map(origin =>
            [origin,Object.hasOwn(ship.actualFreight ?? {},origin)
              ? ship.actualFreight[origin] : recipient.actualFreight ?? null]))}];
      })};
    }
    if (operation === "review_export_sender") {
      if (!Array.isArray(payload.ids)) throw Error("선택한 배송 건을 확인하세요.");
      const nonempty = value => typeof value === "string" && value.trim() !== "";
      return {companyMissing:payload.ids.some(id => {
        const entry = input.workflow?.queue.find(q => q.id === id);
        const order = findOrder(shipments.find(ship => ship.id === entry?.shipmentId));
        if (!["DEALER","RETAIL"].includes(order?.orderType)) return false;
        const sender = entry.snapshot?.sender ?? {};
        return !(nonempty(sender.name) && nonempty(sender.address) &&
          (nonempty(sender.phone) || nonempty(sender.mobile)));
      })};
    }
    throw Error("Unexpected shipment-read mock operation: " + operation);
  };
}

const root = new URL("../", import.meta.url);
const state = JSON.parse(readFileSync(new URL("../crates/bando-data-access/resources/state-seed.json", import.meta.url), "utf8"));
// Synthetic audit records only. Business data in the repository is not changed.
state.settings.excelDirectory = "C:\\BANDO_CI_EXPORTS";
state.exports.push({
  id: "ci-open-export", at: "2026-11-07T05:00:00+09:00",
  filename: "BANDO-CI-EXCEL.xlsx", savedPath: "C:\\BANDO_CI_EXPORTS\\BANDO-CI-EXCEL.xlsx",
  orderIds: [], queueEntryIds: [],
});
// One synthetic STORE shipment exercises file creation followed by separate
// staff confirmation. No real order or carrier data is used.
const storeSender = {
  id: "ci-store-dealer", name: "검증악기", displayName: "검증악기",
  address: "경기도 검증시 테스트로 1", postcode: "04506",
  phone: "031-0000-0000", mobile: "", tier: "wholesale",
};
const storeRecipient = {
  id: "ci-store-recipient", name: "매장시험수취인", address: "서울 테스트구 확인로 3",
  phone: "", mobile: "010-1234-0000", note: "현관 앞",
  items: [{ id: "ci-store-item", name: "기타줄", color: "블랙", quantity: 2, origin: "STORE" }],
};
state.clients.push(storeSender);
state.orders.push({
  id: "ci-store-order", clientId: storeSender.id, orderType: "AGENCY",
  clientSnapshot: storeSender, raw: "CI 매장 출고 검증", recipients: [storeRecipient],
  createdAt: "2026-11-07T09:00:00Z", updatedAt: "2026-11-07T09:00:00Z",
});
state.workflow.sources.push({
  id: "ci-store-source", orderId: "ci-store-order", dealerId: storeSender.id,
  number: 100, raw: "CI 매장 출고", createdAt: "2026-11-07T09:00:00Z",
});
state.workflow.groups.push({
  id: "ci-store-group", rootGroupId: "ci-store-group",
  sourceId: "ci-store-source", dealerId: storeSender.id,
  createdAt: "2026-11-07T09:00:00Z", notices: [], needsNotice: false,
});
state.workflow.shipments.push({
  id: "ci-store-ship", sourceId: "ci-store-source", groupId: "ci-store-group",
  orderId: "ci-store-order", recipientId: storeRecipient.id,
  transferred: true, step: 4, charges: { STORE: 2500 }, chargeMode: "AUTO",
  freightVersion: "ci-1", infoSignature: "ci-1", completedAt: {}, sender: storeSender,
});
state.workflow.queue.push({
  id: "ci-store-queue", shipmentId: "ci-store-ship", origin: "STORE",
  status: "QUEUED", at: "2026-11-07T09:00:00Z", actor: "검증 직원",
  snapshot: {
    recipient: storeRecipient, sender: storeSender, freightCode: "010",
    total: 25000, vat: 0, subtotal: 22500, shipping: 2500,
  },
});

// Date and destination are synthetic; the mock must reflect the native
// category-first, year/month/day naming rule without touching user files.
const storePath = "C:\\BANDO_CI_EXPORTS\\매장 발송\\2026년\\11월\\07일\\20261107(매장1).xlsx";

const archive = [
  {
    id: "receipt:ui-audit-test",
    orderId: "ui-audit-test",
    record: {
      original: "709B 블랙 2개 / 원문 유지 확인",
      at: "2026-11-07T03:00:00+09:00",
      actor: "테스트 직원",
      clientId: "sample-client",
      legacy: false,
    },
  },
  {
    id: "correction:ui-correction-test",
    orderId: "ui-audit-test",
    record: {
      at: "2026-11-07T03:10:00+09:00",
      actor: "테스트 직원",
      reason: "수량 오기 정정",
      before: "709B 블랙 2개 / 원문 유지 확인",
      after: "709B 블랙 3개 / 작업용 원문",
      affectedRecipientIds: ["sample-recipient"],
    },
  },
  {
    id: "legacy:legacy-order",
    orderId: "legacy-order",
    record: {
      original: "과거 기록 참조",
      at: "2026-10-01T00:00:00+09:00",
      actor: "과거 주문 / 최초 접수 검증 불가",
      verified: false,
    },
  },
];

const server = spawn(process.execPath, ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1"], {
  cwd: root,
  stdio: ["ignore", "pipe", "pipe"],
  shell: false,
});
let serverOutput = "";
server.stdout.on("data", (chunk) => (serverOutput += chunk.toString()));
server.stderr.on("data", (chunk) => (serverOutput += chunk.toString()));
let browser;
const url = "http://127.0.0.1:5173/";
try {
  let ready = false;
  for (let i = 0; i < 80; i++) {
    if (server.exitCode !== null) throw new Error("Vite exited early: " + serverOutput);
    try {
      const response = await fetch(url, { signal: AbortSignal.timeout(1200) });
      if (response.ok) { ready = true; break; }
    } catch { /* server still starting */ }
    await pause(500);
  }
  assert.ok(ready, "Vite did not start: " + serverOutput);
  browser = await chromium.launch({ headless: true });
  const page = await browser.newPage({ viewport: { width: 1520, height: 1000 } });
  page.setDefaultTimeout(12000);
  const pageErrors = [];
  page.on("pageerror", (err) => pageErrors.push(err.message));
  await installNativeBusinessFixture(page);
  await page.addInitScript(installShipmentReadMock);
  await page.addInitScript(
    ({ state, archive, storePath }) => {
      let mode = "ORIGINAL";
      let auditRecords = structuredClone(archive);
      const testBackups = new Map();
      let testBackupSequence = 0;
      // Simulate only Tauri's event transport. The OCR phase comes from the
      // native stage, never from clicking the capture button.
      let ocrPhaseCallback;
      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
        unregisterListener: () => { ocrPhaseCallback = undefined; },
      };
      const response = (extra = {}) => ({
        active: mode !== "ORIGINAL", mode, ratio: 0.8,
        handle: mode !== "ORIGINAL" ? "123" : undefined, ...extra,
      });
      window.__TAURI_INTERNALS__ = {
        transformCallback: (callback) => {
          ocrPhaseCallback = callback;
          return 1;
        },
        invoke: async (command, args) => {
          if (command === "plugin:event|listen") return 1;
          if (command === "plugin:event|unlisten") {
            ocrPhaseCallback = undefined;
            return undefined;
          }
          if (command === "cancel_ocr") {
            window.__cancelOcrForTest = true;
            window.__resolveOcrForTest?.();
            return undefined;
          }
          if (command === "open_export_file") {
            window.__lastOpenedExportId = args.id;
            return undefined;
          }
          if (command === "catalog_report") return {
            collectedAt: "2026-11-01T17:42:45.411Z", categories: [], failures: [],
            products: [
              { siteId: "704", name: "검증용 보면대 704",
                variants: [{ url: "https://bandostand.com/product/detail.html?product_no=704" }] },
              { siteId: "705", name: "검증용 스피커 705",
                variants: [{ url: "https://bandostand.com/product/detail.html?product_no=705" }] },
            ],
          };
          if (command === "workspace_mode") return false;
          if (command === "startup_status") return {
            phase: "READY", error: null, attempts: 1, databaseMs: 12,
            readyMs: 18, isTest: false,
          };
          if (command === "startup_metrics") return {
            windowShownMs: null, databaseMs: 12, dataMs: null, readyMs: 18,
          };
          if (command === "retry_startup") {
            throw Error("Healthy mock databases must not be reopened during startup");
          }
          if (command === "business_core_call" &&
              ((args?.domain === "rules" && args.operation === "read_shipments") ||
               (args?.domain === "output" && args.operation === "review_export_sender")))
            return window.__shipmentReadMock(args.operation,args.payload);
          if (command === "hub_notifications_list") return [];
          if (command === "state_load") return structuredClone(state);
          if (command === "business_core_call" &&
              args?.domain === "rules" &&
              args?.operation === "apply_reception_action" &&
              args?.payload?.action === "replace_reception") {
            // Emulate the native reply shape for this UI-only test. The
            // compiled Rust reducer has a separate unit/parity test; never
            // restore the retired TypeScript reducer to the app's runtime.
            const {order,raw,now}=args.payload;
            if (order.confirmedAt) throw Error("확정된 발주 원문은 변경할 수 없습니다.");
            if (raw.length > 100000) throw Error("발주 원문은 100,000자 이내로 붙여넣어 주세요.");
            window.__ocrNativeReplacements = (window.__ocrNativeReplacements ?? 0) + 1;
            return {order:{
              id:order.id,clientId:raw.trim()?order.clientId:"",
              raw,channel:"카카오톡",recipients:[],
              shippingFee:null,applyVat:false,vatAmount:null,
              status:"RECEIVED",notified:false,paid:false,
              postpaidApproved:false,freightCode:"010",
              createdAt:order.createdAt,updatedAt:now,
              orderType:order.orderType??"AGENCY",receptionVersion:1,
              ...(raw.trim()&&order.clientSnapshot?
                {clientSnapshot:structuredClone(order.clientSnapshot)}:{}),
            }};
          }
          if (command === "business_core_call" &&
              args?.domain === "catalog_clients" &&
              args?.operation === "official_links") {
            // Cached links are a read-only result from Rust; this test verifies
            // the React search and URL-selection behavior, not URL validation.
            const report=args.payload?.report;
            if(!report?.products?.length)throw Error("수집본 상품 자료가 없습니다.");
            window.__officialLinksNativeCalls=(window.__officialLinksNativeCalls??0)+1;
            return report.products.flatMap(product=>
              product.variants?.find(variant=>variant.url)?.url
                ? [{name:product.name,url:product.variants.find(v=>v.url).url}]
                : []);
          }
          if (command === "business_core_call" && args?.domain === "rules" &&
              args?.operation === "finalize_billing_history") {
            window.__storeNativeSteps ??= [];
            window.__storeNativeSteps.push("finalize_billing_history");
            // This UI fixture does not modify prices or historical invoices.
            // The billing Rust reducer is checked by native parity tests.
            return {state:structuredClone(args.payload.state)};
          }
          if (command === "business_core_call" && args?.domain === "rules" &&
              args?.operation === "apply_reception_action" &&
              args?.payload?.action === "persisted_reception_state") {
            window.__storeNativeSteps ??= [];
            window.__storeNativeSteps.push("persisted_reception_state");
            return {state:structuredClone(args.payload.state)};
          }
          if (command === "business_core_call" &&
              args?.domain === "output" &&
              args?.operation === "prepare_store_export") {
            // Real ExcelJS serialization and state_save below remain exercised;
            // Rust's export reducer is covered by separate native parity tests.
            const {state:current,ids}=args.payload;
            window.__storeNativeSteps ??= [];
            window.__storeNativeSteps.push("prepare_store_export");
            if (!Array.isArray(ids)||!ids.length||new Set(ids).size!==ids.length)
              throw Error("매장 배송 건 선택 오류");
            const rows=ids.map(id=>{
              const entry=current.workflow.queue.find(x=>x.id===id);
              const ship=current.workflow.shipments.find(x=>x.id===entry?.shipmentId);
              if (entry?.origin!=="STORE"||entry.status!=="QUEUED"||
                  !ship?.transferred||ship.step!==4||!entry.snapshot)
                throw Error("매장 발송 대기 상태의 배송 건만 선택하세요.");
              const rec=entry.snapshot.recipient,send=entry.snapshot.sender;
              const goods=rec.items.map(i=>
                i.name+(i.color&&i.color!=="단일"?" "+i.color:"")+" "+i.quantity+"개"
              ).join(" / ");
              return {queueId:id,shipmentId:ship.id,orderId:ship.orderId,
                values:[rec.name,"",rec.address,rec.phone??"",rec.mobile??"",
                  "","",entry.snapshot.freightCode,goods,"",rec.note??"",
                  send.displayName||send.name,send.postcode??"",send.address,
                  send.phone??"",send.mobile??""]};
            });
            return {revision:current.revision??0,ids:[...ids],rows};
          }
          if (command === "business_core_call" &&
              args?.domain === "output" &&
              args?.operation === "finalize_export") {
            const {state:current,preview,savedPath,origin,exportId,eventId,now}=args.payload;
            window.__storeNativeSteps ??= [];
            window.__storeNativeSteps.push("finalize_export");
            if (origin!=="STORE"||!savedPath?.endsWith(".xlsx")||
                (current.revision??0)!==preview.revision)
              throw Error("매장 Excel 이력 검증 실패");
            const next=structuredClone(current);
            for(const id of preview.ids){
              const queue=next.workflow.queue.find(x=>x.id===id);
              if(!queue||queue.origin!=="STORE"||queue.status!=="QUEUED")
                throw Error("매장 발송 이력에 불일치가 있습니다.");
              Object.assign(queue,{status:"EXPORTED",exportId,exportedAt:now,fileOnly:true});
            }
            const filename=savedPath.split(/[/\\]/).at(-1);
            next.exports.push({id:exportId,at:now,filename,savedPath,
              orderIds:[...new Set(preview.rows.map(r=>r.orderId))],
              queueEntryIds:[...preview.ids],snapshots:preview.ids.map(id=>
                structuredClone(next.workflow.queue.find(q=>q.id===id)))});
            next.workflow.events.push({id:eventId,at:now,
              actor:next.settings.operatorName?.trim()||"직원",
              action:"매장 발송 Excel 작성",
              shipmentIds:[...new Set(preview.rows.map(r=>r.shipmentId))],
              after:{exportId,filename}});
            return {next,filename,exportId};
          }
          if (command === "business_core_call" &&
              args?.domain === "rules" &&
              args?.operation === "apply_workflow_action" &&
              args?.payload?.action === "mark_store_sent") {
            window.__storeNativeSteps ??= [];
            window.__storeNativeSteps.push("mark_store_sent");
            const next=structuredClone(args.payload.state);
            const queue=next.workflow.queue.find(q=>q.id===args.payload.queueId);
            if(queue?.origin!=="STORE"||queue.status!=="EXPORTED"||!queue.fileOnly)
              throw Error("매장 발송 Excel 이력을 먼저 확인하세요.");
            queue.status="STORE_SENT";
            queue.fileOnly=false;
            return {state:next};
          }
          if (command === "business_core_call" &&
              args?.domain === "rules" &&
              args?.operation === "validate_workflow" &&
              window.__storeNativeSteps?.includes("mark_store_sent")) {
            return {valid:true};
          }
          if (command === "backup_create") {
            if (!window.__ciManualBackupScenario) {
              window.__storeSafetyBackup = structuredClone(state);
              window.__storeNativeSteps ??= [];
              window.__storeNativeSteps.push("backup_create");
              return "C:\\BANDO_CI_BACKUPS\\before-store-export.sqlite";
            }
            const name = "C:\\BANDO_CI_BACKUPS\\manual-ui-" + (++testBackupSequence) + ".sqlite";
            testBackups.set(name, { state: structuredClone(state), audit: structuredClone(auditRecords) });
            return name;
          }
          if (command === "backup_list") return [...testBackups.keys()];
          if (command === "backup_restore") {
            const entry = testBackups.get(args.filename);
            if (!entry) throw Error("The selected mock backup does not exist");
            const previousRevision = state.revision ?? 0;
            const undoState = structuredClone(state);
            const undoAudit = structuredClone(auditRecords);
            state = structuredClone(entry.state);
            state.revision = Math.max(previousRevision, state.revision ?? 0) + 1;
            auditRecords = structuredClone(entry.audit);
            const undo = "C:\\BANDO_CI_BACKUPS\\pre-restore-ui-" +
              (++testBackupSequence) + ".sqlite";
            testBackups.set(undo, { state: undoState, audit: undoAudit });
            window.__testRestoreCount = (window.__testRestoreCount ?? 0) + 1;
            return undefined;
          }
          if (command === "save_store_workbook") {
            if (!window.__storeSafetyBackup?.workflow.queue.some(q => q.id === "ci-store-queue" && q.status === "QUEUED"))
              throw Error("STORE export requires a pre-export safety backup");
            window.__storeNativeSteps ??= [];
            window.__storeNativeSteps.push("save_store_workbook");
            if (!Array.isArray(args.bytes) || args.bytes.length <= 1000) throw Error("Invalid workbook bytes");
            window.__storeWorkbookSaved = args.bytes.slice(0, 4).join(",") === "80,75,3,4";
            return storePath;
          }
          if (command === "state_save") {
            const priorOrderIds = new Set(state.orders.map((order) => order.id));
            for (const order of args.state.orders) {
              if (order.confirmedAt && !priorOrderIds.has(order.id)) {
                auditRecords.push({
                  id: "receipt:" + order.id, orderId: order.id,
                  record: structuredClone(order.receipt),
                });
              }
            }
            state = structuredClone(args.state);
            state.revision = (state.revision ?? 0) + 1;
            window.__storeCommit = structuredClone(state.workflow.queue.find(
              (q) => q.id === "ci-store-queue"));
            return structuredClone(state);
          }
          if (command === "receipt_archive") return structuredClone(auditRecords);
          if (command === "capture_ocr") {
            if (window.__ocrSelectionDelayForTest) {
              window.__ocrSelectionStartedForTest = true;
              await new Promise((resolve) => { window.__finishSelectionForTest = resolve; });
              window.__ocrSelectionDelayForTest = false;
            }
            if (window.__cancelOcrForTest) {
              window.__cancelOcrForTest = false;
              throw Error("OCR_CANCELLED");
            }
            ocrPhaseCallback?.({
              event: "bando-ocr-phase", id: 1, payload: "recognizing",
            });
            if (window.__ocrDelayForTest) {
              await new Promise((resolve) => { window.__resolveOcrForTest = resolve; });
            }
            if (window.__cancelOcrForTest) {
              window.__cancelOcrForTest = false;
              throw Error("OCR_CANCELLED");
            }
            if (window.__ocrFailureForTest) throw Error("OCR 인식 실패 (종료 코드 0xC0000135). 필수 Windows DLL을 찾을 수 없습니다.");
            return {
            text: "709B 2개",
            imageDataUrl: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScL/nwAAAABJRU5ErkJggg==",
            width: 1, height: 1,
            };
          }
          if (command === "choose_excel_directory") return "C:\\BANDO_CI_SELECTED";
          if (command === "open_excel_directory") return undefined;
          if (command === "open_daily_excel_directory") {
            window.__openedDailyExcelFolders ??= [];
            window.__openedDailyExcelFolders.push(args.kind);
            return undefined;
          }
          if (command === "dock_region_native") return undefined;
          if (command === "dock_status_native") return response();
          if (command === "dock_cycle_native") {
            return response({ selectionRequired: mode === "ORIGINAL" });
          }
          if (command === "dock_mode_native") {
            if (mode === "ORIGINAL") throw Error("Kakao must connect before layout selection");
            if (!["OVERLAP", "STACK"].includes(args.mode)) throw Error("Invalid Kakao view mode");
            window.__kakaoTestCalls.push(["mode",args.mode]);
            mode = args.mode;
            return response();
          }
          if (command === "dock_stop_native") {
            window.__kakaoTestCalls.push(["stop"]);
            mode = "ORIGINAL"; return response();
          }
          if (command === "dock_start_native") {
            window.__kakaoTestCalls = [["start",args.handle,args.ratio]];
            mode = "OVERLAP"; return response();
          }
          if (command === "dock_windows_native") return [
            { handle: "123", title: "카카오톡", processId: 11, kind: "MAIN" },
            { handle: "456", title: "테스트 대화", processId: 11, kind: "CHAT" },
          ];
          if (command === "dock_select_native") { mode = "OVERLAP"; return response(); }
          if (command === "business_core_call") return window.__nativeBusinessFixture(args);
          throw Error("Unexpected native IPC in UI smoke test: " + command);
        },
      };
    },
    { state, archive, storePath },
  );
  await page.goto(url);
  // The OS screenshot and PaddleOCR are native. The browser verifies the
  // actual staff review flow with mocked IPC, including cancel and apply.
  const captureButton = page.getByRole("button", { name: "캡처 범위 지정" });
  await page.evaluate(() => {
    window.__ocrSelectionDelayForTest = true;
    window.__ocrDelayForTest = true;
  });
  await captureButton.click();
  const ocrProgress = page.getByRole("status", { name: "OCR 진행 상태" });
  await page.waitForFunction(() => window.__ocrSelectionStartedForTest);
  if (await ocrProgress.isVisible()) {
    throw Error("OCR 처리 중 표시가 범위 지정 중에 나타나면 안 됩니다.");
  }
  await page.evaluate(() => window.__finishSelectionForTest?.());
  await ocrProgress.waitFor();
  await ocrProgress.getByText("OCR 처리 중…").waitFor();
  if (await captureButton.textContent() !== "캡처 범위 지정") {
    throw Error("OCR capture button label must remain unchanged while busy");
  }
  if (!(await captureButton.isDisabled())) {
    throw Error("OCR capture button must remain disabled while processing");
  }
  await page.evaluate(() => {
    window.__ocrDelayForTest = false;
    window.__resolveOcrForTest?.();
  });
  await ocrProgress.waitFor({ state: "detached" });
  let ocrReview = page.getByRole("dialog", { name: "OCR 문자 인식 검토" });
  await ocrReview.waitFor();
  await ocrReview.getByRole("button", { name: "닫기", exact: true }).click();
  await ocrReview.waitFor({ state: "detached" });
  // Cancelling the recognition subprocess is not an OCR failure and must
  // return to the unchanged receipt without an error modal.
  await page.evaluate(() => { window.__ocrDelayForTest = true; });
  await captureButton.click();
  await ocrProgress.waitFor();
  await ocrProgress.getByRole("button", { name: "취소", exact: true }).click();
  await ocrProgress.waitFor({ state: "detached" });
  if (await page.getByRole("dialog", { name: "OCR 실행 오류" }).count())
    throw Error("OCR cancellation is a normal action, not a processing error");
  await page.evaluate(() => { window.__ocrDelayForTest = false; });
  await page.evaluate(() => { window.__ocrFailureForTest = true; });
  await captureButton.click();
  const ocrFailure = page.getByRole("dialog", { name: "OCR 실행 오류" });
  await ocrFailure.waitFor();
  await ocrFailure.getByText(/0xC0000135/).waitFor();
  await ocrFailure.getByRole("button", { name: "닫기", exact: true }).click();
  await ocrFailure.waitFor({ state: "detached" });
  await page.evaluate(() => { window.__ocrFailureForTest = false; });
  // Capture is an intake-only action. Cancel and recognition failure must
  // preserve the empty draft before the successful application leaves intake.
  await page.getByLabel("새 발주서 입력 대기", { exact: true }).waitFor();
  assert.equal(await page.evaluate(() => window.__ocrNativeReplacements ?? 0), 0,
    "Cancelled or failed OCR must never replace the reception");
  await captureButton.click();
  ocrReview = page.getByRole("dialog", { name: "OCR 문자 인식 검토" });
  await ocrReview.waitFor();
  await ocrReview.getByRole("textbox", { name: "OCR 인식 문구 편집" })
    .fill("709B 2개\\n김테스트");
  await ocrReview.getByRole("button", { name: "원문 교체" }).click();
  await ocrReview.waitFor({ state: "detached" });
  assert.equal(await page.evaluate(() => window.__ocrNativeReplacements),1,
    "OCR replacement must invoke Rust apply_reception_action, not a legacy TS mutation");
  await page.waitForFunction(() =>
    document.querySelector(".source-document")?.textContent?.includes("709B 2개"));
  await captureButton.waitFor({ state: "detached" });
  // At the minimum Windows layout, the three source actions must remain
  // inside the source panel instead of being clipped by the 50:50 split.
  await page.setViewportSize({ width: 1024, height: 700 });
  await page.waitForFunction(() => {
    const pane = document.querySelector(".source-pane");
    const toolbar = pane?.querySelector(".source-actions");
    return pane && toolbar && toolbar.getBoundingClientRect().height > 30;
  });
  for (const label of ["내용 삭제", "수동 분류", "AI 분석"]) {
    const control = page.locator(".source-pane .source-actions").getByRole("button", { name: label });
    await control.waitFor();
    const inside = await control.evaluate((button) => {
      const panel = button.closest(".source-pane")?.getBoundingClientRect();
      const rect = button.getBoundingClientRect();
      return !!panel && rect.height >= 25 &&
        rect.top >= panel.top && rect.bottom <= panel.bottom + 1;
    });
    assert.ok(inside, "Source action is clipped: " + label);
  }
  await page.setViewportSize({ width: 1520, height: 1000 });
  await page.reload();
  const nav = page.getByRole("navigation", { name: "업무 메뉴" });
  await nav.getByRole("button", { name: "엑셀 관리" }).click();
  await page.getByRole("button", { name: "엑셀 작성 이력" }).click();
  const exportRow = page.getByRole("row").filter({ hasText: "BANDO-CI-EXCEL.xlsx" });
  await exportRow.getByRole("button", { name: "파일 열기", exact: true }).click();
  await page.waitForFunction(() => window.__lastOpenedExportId === "ci-open-export");
  await exportRow.getByRole("button", { name: "파일 경로 복사" }).waitFor();
  await nav.getByRole("button", { name: "설정" }).click();
  await page.getByRole("tab", { name: "파일 관리" }).click();
  await page.getByRole("heading", { name: "Excel 보관함 위치" }).waitFor();
  const folderHelp = page.getByRole("button", { name: "Excel 보관함 위치 도움말" });
  await folderHelp.hover();
  await page.getByRole("tooltip").getByText(
    "공장 발송, 매장 발송, 공장 회신, 상품 관리, 거래처 관리 파일을 구분하고 날짜별 폴더에 보관합니다."
  ).waitFor();
  await page.getByRole("button", { name: "보관함 폴더 선택", exact: true }).click();
  await page.getByText("C:\\BANDO_CI_SELECTED").waitFor();
  await page.getByRole("button", { name: "보관함 열기", exact: true }).click();
  await page.getByRole("tab", { name: "데이터 관리" }).click();
  const unsaved = page.getByRole("dialog", { name: "저장하지 않은 변경사항" });
  await unsaved.waitFor();
  await unsaved.getByRole("button", { name: "저장 안 함" }).click();
  await unsaved.waitFor({ state: "detached" });
  await page.getByRole("button", { name: "감사 기록 열기" }).click();
  await page.getByText("3건 조회").waitFor();
  await page.locator("summary", { hasText: "ui-audit-test" }).first().click();
  await page.getByText("709B 블랙 2개 / 원문 유지 확인", { exact: true }).first().waitFor();
  // The before / after data must appear separately under a correction detail.
  await page.locator("summary", { hasText: "원문 정정" }).click();
  await page.getByText("정정 전 작업용 원문", { exact: true }).waitFor();
  await page.getByText("정정 후 작업용 원문", { exact: true }).waitFor();
  await page.getByText("709B 블랙 3개 / 작업용 원문", { exact: true }).waitFor();
  await page.getByText("정정 사유: 수량 오기 정정", { exact: true }).waitFor();
  // Search updates the list without modifying source contents.
  await page.getByRole("textbox", { name: "접수 감사 기록 검색" }).fill("과거 기록 참조");
  await page.getByText("1건 조회").waitFor();
  await page.locator("summary", { hasText: "독립 감사 미확인" }).waitFor();
  await page.getByRole("textbox", { name: "접수 감사 기록 검색" }).fill("없는 문구");
  await page.getByText("0건 조회").waitFor();
  await page.getByText("조회 조건에 맞는 감사 기록이 없습니다.").waitFor();
  // Browser reload proves the React screen can rehydrate from a later IPC read.
  await page.reload();
  await nav.getByRole("button", { name: "설정" }).click();
  await page.getByRole("tab", { name: "데이터 관리" }).click();
  await page.getByRole("button", { name: "감사 기록 열기" }).click();
  await page.getByText("3건 조회").waitFor();
  // Two explicit layouts inside one Kakao pane; connection is not a view.
  await page.reload();
  const connectKakao = page.getByRole("button", { name: "카카오톡 연결", exact: true });
  await connectKakao.click();
  const modes = page.getByRole("group", { name: "카카오톡 보기 및 연결 관리", exact: true });
  await modes.waitFor();
  assert.equal(await page.getByRole("dialog", { name: "연결할 카카오톡 창 선택" }).count(), 0,
    "v0.8.10 connects directly without requiring an unnecessary picker");
  const overlap = modes.getByRole("button", { name: "함께 보기" });
  const split = modes.getByRole("button", { name: "나누어 보기" });
  await overlap.waitFor();
  assert.equal(await overlap.getAttribute("aria-pressed"), "true");
  await split.click();
  assert.equal(await split.getAttribute("aria-pressed"), "true");
  assert.equal(await overlap.getAttribute("aria-pressed"), "false");
  assert.equal(await page.locator(".hub-kakao-slot").isVisible(), true,
    "legacy 나누어 보기 must not hide the Kakao pane");
  await overlap.click();
  assert.equal(await overlap.getAttribute("aria-pressed"), "true");
  await modes.getByRole("button", { name: "카카오톡 연결 해제" }).click();
  await connectKakao.waitFor();
  await modes.waitFor({ state: "detached" });
  assert.deepEqual(await page.evaluate(() => window.__kakaoTestCalls), [
    ["start","456",0.8],["mode","STACK"],["mode","OVERLAP"],["stop"]
  ], "Kakao layout changes must preserve connection and disconnect explicitly");
  console.log("PASS: Kakao direct connection, two layouts and explicit disconnect");
  // STORE file is a frozen Logen workbook, not proof of shipment.
  await nav.getByRole("button", { name: "엑셀 관리" }).click();
  const factoryFolder = page.getByRole("button", { name: "오늘 공장 Excel 폴더 열기" });
  assert.equal(await factoryFolder.isDisabled(), false);
  await factoryFolder.click();
  await page.waitForFunction(() => window.__openedDailyExcelFolders?.length === 1);
  await page.getByRole("button", { name: "매장 발송 대기" }).click();
  const storeFolder = page.getByRole("button", { name: "오늘 매장 Excel 폴더 열기" });
  assert.equal(await storeFolder.isDisabled(), false);
  await storeFolder.click();
  await page.waitForFunction(() => window.__openedDailyExcelFolders?.length === 2);
  assert.deepEqual(await page.evaluate(() => window.__openedDailyExcelFolders),
    ["FACTORY","STORE"], "Each Excel tab must open its own dated folder");
  console.log("PASS: daily factory and store Excel folder buttons work without selected orders");
  const queuedRow = page.getByRole("row").filter({ hasText: "매장시험수취인" });
  await queuedRow.getByRole("checkbox", { name: "엑셀 선택 매장시험수취인" }).check();
  assert.ok(await page.evaluate(() => window.__shipmentReadCalls.includes("read_shipments")),
    "Excel queue must use the native shipment projection");
  await page.waitForFunction(() => window.__shipmentReadCalls.includes("review_export_sender"));
  await page.getByRole("button", { name: "선택 1건 매장 Excel 작성" }).click();
  await page.getByRole("dialog", { name: "작업 확인" })
    .getByRole("button", { name: "확인", exact: true }).click();
  await page.waitForFunction(() =>
    window.__storeWorkbookSaved === true && window.__storeCommit?.status === "EXPORTED" &&
    window.__storeCommit?.fileOnly === true);
  await page.getByRole("button", { name: "엑셀 작성 이력" }).click();
  const storeHistory = page.getByRole("row").filter({ hasText: "20261107(매장1).xlsx" });
  await storeHistory.getByRole("button", { name: "파일 경로 복사" }).waitFor();
  await storeHistory.locator("summary", { hasText: "관련 주문" }).click();
  await storeHistory.getByRole("button", { name: "매장 발송 확인" }).click();
  await page.getByRole("dialog", { name: "작업 확인" })
    .getByRole("button", { name: "확인", exact: true }).click();
  await page.waitForFunction(() => window.__storeCommit?.status === "STORE_SENT");
  const storeSteps=await page.evaluate(() => window.__storeNativeSteps);
  const backupIndex=storeSteps.indexOf("backup_create");
  const workbookIndex=storeSteps.indexOf("save_store_workbook");
  const finalizeIndex=storeSteps.indexOf("finalize_export");
  assert.ok(backupIndex>=0 && workbookIndex>backupIndex && finalizeIndex>workbookIndex,
    "STORE must back up before workbook creation and finalize only after file save: "+storeSteps);
  assert.ok(storeSteps.includes("prepare_store_export") &&
    storeSteps.includes("finalize_export") &&
    storeSteps.includes("mark_store_sent") &&
    storeSteps.includes("finalize_billing_history") &&
    storeSteps.includes("persisted_reception_state"),
    "STORE workflow must exercise native export, billing and reception save boundaries: "+storeSteps);
  // Cached product discovery must only populate the URL. No price or DB
  // update may occur until the separate live detail review is approved.
  await nav.getByRole("button", { name: "상품 관리" }).click();
  await page.getByRole("button", { name: "상품 추가" }).click();
  await page.getByRole("button", { name: "내장 수집본에서 상품 찾기" }).click();
  await page.getByText("2026년 11월 1일에 저장된 카탈로그의 상품 링크 2개입니다.", { exact: false }).waitFor();
  assert.equal(await page.evaluate(()=>window.__officialLinksNativeCalls),1,
    "Bundled product links must be read through Rust official_links IPC");
  await page.getByRole("textbox", { name: "수집본 상품 검색" }).fill("704");
  await page.getByText("검색 결과 1개 / 최대 40개 표시").waitFor();
  await page.getByRole("button", { name: "검증용 보면대 704" }).click();
  assert.equal(await page.locator('input[placeholder^="https://bandostand.com/product/"]').inputValue(),
    "https://bandostand.com/product/detail.html?product_no=704");
  // Verify the supported data-management UI in the ordinary synthetic workspace.
  // No retired developer mode, developer UI or real SQLite is involved.
  await page.reload();
  await page.evaluate(() => { window.__ciManualBackupScenario = true; });
  await nav.getByRole("button", { name: "설정" }).click();
  const settingsTabs = page.getByRole("tablist", { name: "설정 분류" });
  await settingsTabs.getByRole("tab", { name: "기본 설정", exact: true }).waitFor();
  assert.deepEqual(await settingsTabs.getByRole("tab").allTextContents(),
    ["기본 설정","파일 관리","데이터 관리","시스템"],
    "The archived developer settings panel must not return to the application");
  await settingsTabs.getByRole("tab", { name: "데이터 관리", exact: true }).click();
  await page.getByRole("heading", { name: /데이터 백업 및 복구/ }).waitFor();

  // Same synthetic mutation and full restoration oracle as the standalone
  // backup regression. All browser IPC is mocked; no actual SQLite is opened.
  const drill = await tsImport("./../tests/rust-migration/oracles/backup-restore-drill.ts", import.meta.url);
  const before = await page.evaluate(async () => ({
    state: await window.bando.load(), archive: await window.bando.receiptArchive(),
  }));
  await page.getByRole("button", { name: "지금 백업", exact: true }).click();
  const backup = page.locator(".history").filter({hasText:"manual-ui-1.sqlite"});
  await backup.getByRole("button", { name: "이 백업으로 복구", exact: true }).waitFor();
  const sample = drill.buildDrillMutation(before.state, "ci-browser-backup", "2026-11-07T09:00:00Z");
  const after = await page.evaluate(async (next) => window.bando.save(next), sample.next);
  const changedChecks = drill.verifyDrillMutation(after, sample);
  assert.ok(changedChecks.every(check => check.passed), JSON.stringify(changedChecks));
  assert.ok(after.revision > (before.state.revision ?? 0));
  await backup.getByRole("button", { name: "이 백업으로 복구", exact: true }).click();
  const restoreDialog = page.getByRole("dialog", { name: "작업 확인" });
  await restoreDialog.waitFor();
  await restoreDialog.getByText(/현재 데이터는 먼저 안전 백업으로 보관합니다/).waitFor();
  await restoreDialog.getByRole("button", { name: "확인", exact: true }).click();
  await restoreDialog.waitFor({state:"detached"});
  await page.waitForFunction(() => window.__testRestoreCount === 1);
  const restored = await page.evaluate(async () => ({
    state: await window.bando.load(), archive: await window.bando.receiptArchive(),
  }));
  const checks = drill.verifyDrillRestore(before.state, restored.state,
    before.archive, restored.archive, sample, after.revision);
  assert.ok(checks.every(check => check.passed), JSON.stringify(checks));
  const backupNames = await page.evaluate(() => window.bando.backups());
  assert.ok(backupNames.some(name => name.includes("pre-restore-ui-")));
  console.log("PASS: four settings tabs and actual data management backup/restore", JSON.stringify(checks));
  // Account add/delete must save without a false conflict after Rust JSON reorders object keys.
  const settingsPage = await browser.newPage({ viewport: { width: 1520, height: 1000 } });
  const settingsErrors = [];
  settingsPage.on("pageerror", (err) => settingsErrors.push(err.message));
  const accountFixture = structuredClone(state);
  accountFixture.settings.factoryReplyDirectory = "";
  accountFixture.settings.accounts = [
    { bank: "검증은행A", holder: "시험A", id: "ci-account-a", number: "000-0001" },
    { bank: "검증은행B", holder: "시험B", id: "ci-account-b", number: "000-0002" },
  ];
  accountFixture.settings.brandAccounts = {
    BANDOMALL: "ci-account-b",
    BANDOSTAND: "ci-account-a",
  };
  await installNativeBusinessFixture(settingsPage);
  await settingsPage.addInitScript(({ initial }) => {
    let current = structuredClone(initial);
    let working = [];
    let notices = [];
    window.__accountUnexpectedIpc=[];
    const normalized = (value) =>
      Array.isArray(value) ? value.map(normalized) :
      value && typeof value === "object"
        ? Object.fromEntries(Object.entries(value).sort(([left], [right]) =>
            left < right ? -1 : left > right ? 1 : 0)
          .map(([key, entry]) => [key, normalized(entry)]))
        : value;
    current = normalized(current);
    window.__TAURI_INTERNALS__ = {
      invoke: async (command, args = {}) => {
        if (command === "startup_status")
          return { phase: "READY", attempts: 1, isTest: false };
        if (command === "startup_metrics")
          return { windowShownMs: null, databaseMs: 1, dataMs: null, readyMs: 1 };
        if (command === "workspace_mode") return false;
        if (command === "state_load") return structuredClone(current);
        if (command === "working_receptions_load") return structuredClone(working);
        if (command === "working_receptions_replace") {
          if (!Array.isArray(args.orders) || args.orders.some(o=>!o.id) ||
              new Set(args.orders.map(o=>o.id)).size!==args.orders.length)
            throw Error("Invalid working reception payload");
          working=structuredClone(args.orders);
          return;
        }
        if (command === "hub_notifications_list") {
          window.__accountNotificationReads=(window.__accountNotificationReads??0)+1;
          return structuredClone(notices);
        }
        if (command === "hub_notifications_add") {
          const notice=structuredClone(args.notice);
          if (!notice || notice.priority !== "critical") throw Error("Invalid critical notification");
          notices=[notice,...notices].slice(0,100);
          window.__accountCriticalNotices=structuredClone(notices);
          return structuredClone(notices);
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "factory_reply_review_statuses") {
          window.__accountNativeReviewReads=(window.__accountNativeReviewReads??0)+1;
          throw Error("Factory reply history must not run in the background of account settings");
        }
        if (command === "factory_reply_watch_scan") {
          window.__accountWatchScans=(window.__accountWatchScans??0)+1;
          throw Error("Disabled factory directory must not be scanned");
        }
        if (command === "dock_status_native")
          return { active: false, ratio: 0.8 };
        if (command === "settings_patch") {
          const before = current.settings;
          for (const [key, value] of Object.entries(args.changes)) {
            const equal = (a, b) => JSON.stringify(normalized(a ?? null)) === JSON.stringify(normalized(b ?? null));
            if (!equal(before[key], args.expected[key]) && !equal(before[key], value))
              throw Error("실제 저장 시 동시 변경 충돌: " + key);
          }
          current.settings = normalized({ ...current.settings, ...args.changes });
          current.revision = (current.revision ?? 0) + 1;
          window.__accountSave = { changes: structuredClone(args.changes), saved: true };
          return structuredClone(current);
        }
        if (command === "business_core_call") return window.__nativeBusinessFixture(args);
        window.__accountUnexpectedIpc.push(command);
        throw Error("Unexpected account reproduction IPC: " + command);
      },
    };
  }, { initial: accountFixture });

  await settingsPage.goto(url);
  const settingsNav = settingsPage.getByRole("navigation", { name: "업무 메뉴" });
  await settingsNav.getByRole("button", { name: "설정" }).click();
  await settingsPage.getByRole("tab", { name: "기본 설정" }).waitFor();
  // Case A: add a third account, then successfully save it.
  await settingsPage.getByRole("button", { name: /계좌 추가/ }).click();
  await settingsPage.getByRole("textbox", { name: "은행명 3" }).fill("검증은행C");
  await settingsPage.getByRole("textbox", { name: "계좌번호 3" }).fill("000-0003");
  await settingsPage.getByRole("textbox", { name: "예금주 3" }).fill("시험C");
  await settingsPage.getByRole("button", { name: "설정 저장" }).click();
  await settingsPage.waitForFunction(() => window.__accountSave?.saved === true);
  await settingsPage.waitForFunction(() => !document.body.textContent?.includes("저장하지 않은 설정이 있습니다.") &&
    !document.body.textContent?.includes("다른 작업에서 같은 설정이 변경되었습니다."));
  const accountAddAlerts=await settingsPage.getByRole("alert").allTextContents();
  assert.deepEqual(accountAddAlerts,[],
    "Account add save must not show an error: "+JSON.stringify(accountAddAlerts));
  assert.equal(await settingsPage.getByRole("button", { name: "설정 저장" }).isDisabled(), false);
  await settingsPage.waitForFunction(() => (window.__accountNotificationReads??0)>0);
  assert.deepEqual(await settingsPage.evaluate(() => ({
    reviewReads:window.__accountNativeReviewReads??0,
    watchScans:window.__accountWatchScans??0,
  })), {reviewReads:0,watchScans:0},
    "Account editing must not query factory history or scan a disabled directory");
  const notificationButton=settingsPage.locator("button.header-notifications-button");
  await notificationButton.waitFor({state:"visible"});
  const notificationState=await notificationButton.evaluate(button=>({
    title:button.title,label:button.getAttribute("aria-label"),
    unexpected:window.__accountUnexpectedIpc??[],
    critical:window.__accountCriticalNotices??[],
  }));
  assert.equal(notificationState.title,"알림",
    "Notification storage must load without a storage-error indicator: "+JSON.stringify(notificationState));
  assert.equal(notificationState.label,"알림",
    "Ordinary account editing must not generate critical alerts: "+JSON.stringify(notificationState));
  const addChanges = await settingsPage.evaluate(() => window.__accountSave.changes);
  assert.equal(addChanges.accounts.length, 3);
  console.log("PASS: adding a third account saves with no false conflict");

  // Case B: reload initial saved fixture; deleting B changes accounts and
  // rebuilds brandAccounts in insertion order (Rust returns key-sorted JSON).
  await settingsPage.reload();
  await settingsNav.getByRole("button", { name: "설정" }).click();
  await settingsPage.getByRole("button", { name: "계좌 삭제 2" }).click();
  await settingsPage.getByRole("button", { name: "설정 저장" }).click();
  await settingsPage.waitForFunction(() => window.__accountSave?.saved === true);
  await settingsPage.waitForFunction(() => !document.body.textContent?.includes("저장하지 않은 설정이 있습니다.") &&
    !document.body.textContent?.includes("다른 작업에서 같은 설정이 변경되었습니다."));
  const accountDeleteAlerts=await settingsPage.getByRole("alert").allTextContents();
  assert.deepEqual(accountDeleteAlerts,[],
    "Account deletion must not show an error: "+JSON.stringify(accountDeleteAlerts));
  assert.equal(await settingsPage.getByRole("button", { name: "설정 저장" }).isDisabled(), false);
  const deleteChanges = await settingsPage.evaluate(() => window.__accountSave.changes);
  assert.equal(deleteChanges.accounts.length, 1);
  console.log("PASS: deleting an account saves with no false conflict");
  // Page navigation must honor Save / Don't Save / Cancel.
  // Reload after the account persistence cases to test navigation with a settled baseline.
  await settingsPage.reload();
  await settingsNav.getByRole("button", { name: "설정" }).click();
  await settingsPage.getByRole("tab", { name: "기본 설정" }).waitFor();
  const operator = settingsPage.getByRole("textbox", { name: "작업자 이름" });
  await operator.fill("이동 테스트 담당");
  console.log("NAV_BEFORE", JSON.stringify({
    typed: await operator.inputValue(),
    dirtyCount: await settingsPage.locator(".draft-status").count(),
    dirtyText: await settingsPage.locator(".draft-status").allTextContents(),
    visibleDirty: await settingsPage.getByText("저장하지 않은 설정이 있습니다.").isVisible(),
    settingsTab: await settingsPage.getByRole("tab", { name: "기본 설정" }).getAttribute("aria-selected"),
  }));
  await settingsNav.getByRole("button", { name: "상품 관리" }).click();
  const leaveDialog = settingsPage.getByRole("dialog", { name: "변경사항 저장" });
  try {
    await leaveDialog.waitFor({ timeout: 4500 });
  } catch (error) {
    console.log("NAV_DEBUG", JSON.stringify({
      settingsText: await settingsPage.getByText("저장하지 않은 설정이 있습니다.").count(),
      notices: await settingsPage.locator(".app-notice").allTextContents(),
      dialogs: await settingsPage.locator("dialog").count(),
      productHeader: await settingsPage.getByRole("heading", { name: /상품 가격표/ }).count(),
      operator: await operator.inputValue().catch(() => "unmounted"),
    }));
    throw error;
  }
  await leaveDialog.getByRole("button", { name: "취소" }).click();
  assert.equal(await operator.inputValue(), "이동 테스트 담당");
  // Save before leaving: only the edited settings key is persisted.
  await settingsNav.getByRole("button", { name: "상품 관리" }).click();
  await leaveDialog.getByRole("button", { name: "저장", exact: true }).click();
  await settingsPage.waitForFunction(() => window.__accountSave?.changes?.operatorName === "이동 테스트 담당");
  await settingsPage.getByRole("heading", { name: /상품 가격표/ }).waitFor();
  // Discard before leaving must preserve the last committed value.
  await settingsNav.getByRole("button", { name: "설정" }).click();
  const operatorAgain = settingsPage.getByRole("textbox", { name: "작업자 이름" });
  await operatorAgain.fill("버릴 임시 작업");
  await settingsNav.getByRole("button", { name: "상품 관리" }).click();
  await leaveDialog.getByRole("button", { name: "저장 안 함" }).click();
  await settingsPage.getByRole("heading", { name: /상품 가격표/ }).waitFor();
  const savedOperator = await settingsPage.evaluate(() => window.__accountSave.changes.operatorName);
  assert.equal(savedOperator, "이동 테스트 담당");
  assert.deepEqual(settingsErrors, [], "Settings page errors: " + settingsErrors.join("\\n"));
  assert.equal(await settingsPage.evaluate(() => window.__accountNativeReviewReads??0),0,
    "Account navigation must not revive retired background factory review");
  await settingsPage.close();
  // Real React navigation tests with isolated synthetic Tauri data. Each choice
  // is clicked in its real modal; no user data or production SQLite is touched.
  const navFixture = structuredClone(state);
  navFixture.shipping ??= {};
  navFixture.shipping.groups ??= [];
  navFixture.shipping.groups.push({
    id: "ci-ui-shipgroup", name: "검증용 배송 그룹", deletedAt: null,
    current: { version: "ci-1", at: "2026-11-01T00:00:00Z", maxBundle: 2,
      maxConfirmed: true, fees: { "1": 3000, "2": 4500 }, note: "" },
    history: [],
  });
  navFixture.brands ??= [];
  navFixture.brands.push(
    { id:"ci-brand-a", name:"CI검증브랜드A", korean:"", aliases:[], evidenceUrl:"https://example.org/ci-a" },
    { id:"ci-brand-b", name:"CI검증브랜드B", korean:"", aliases:[], evidenceUrl:"https://example.org/ci-b" },
  );
  const aliasProduct = navFixture.products.find(p => p.catalog !== "DEMO" && p.variants?.length);
  navFixture.aliases ??= [];
  navFixture.aliases.push(
    { id:"ci-alias-a", text:"CI회귀별칭A", productId:aliasProduct.id,
      variantId:aliasProduct.variants[0].id, clientId:null, actor:"CI", createdAt:"2026-11-10T00:00:00Z" },
    { id:"ci-alias-b", text:"CI회귀별칭B", productId:aliasProduct.id,
      variantId:aliasProduct.variants[0].id, clientId:null, actor:"CI", createdAt:"2026-11-10T00:00:00Z" },
  );
  const navPage = await browser.newPage({ viewport: { width: 1520, height: 1000 } });
  navPage.setDefaultTimeout(8000);
  const navErrors = [];
  navPage.on("pageerror", (err) => navErrors.push(err.message));
  await installNativeBusinessFixture(navPage);
  await navPage.addInitScript(installShipmentReadMock);
  await navPage.addInitScript(({ initial }) => {
    let current = structuredClone(initial);
    const saveLog = [];
    // An in-browser mock still models the native notification contract.
    // The actual disk durability gate uses real Tauri / SQLite on Windows.
    let storedHubNotices = [];
    // Model the independent working-copy table, not confirmed state_save.
    // Only the dedicated restart scenario opts into reload persistence.
    const workingKey="ci-working-receptions";
    let working=JSON.parse(sessionStorage.getItem(workingKey)??"[]");
    window.__navWorkingReads=0;
    window.__navWorkingWrites=0;
    window.__navSaved = () => ({ state: structuredClone(current), saves: structuredClone(saveLog),
      working:structuredClone(working) });
    function assertWorkingPayload(orders) {
      if(!Array.isArray(orders)||orders.some(o=>!o.id)||
        new Set(orders.map(o=>o.id)).size!==orders.length)
        throw Error("Invalid working reception payload");
    }
    window.__navOcrCalls=[];
    let navOcrPhaseCallback;
    window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      unregisterListener: () => { navOcrPhaseCallback = undefined; },
    };
    window.__injectPostSaveReadFailure = false;
    window.__nextLoadMustFail = false;
    window.__postSaveReadFaultObserved = false;
    window.__TAURI_INTERNALS__ = {
      transformCallback: (callback) => {
        navOcrPhaseCallback = callback;
        return 1;
      },
      invoke: async (command, args = {}) => {
        if (command === "plugin:event|listen") {
          window.__navOcrCalls.push("listen");
          return 1;
        }
        if (command === "plugin:event|unlisten") {
          navOcrPhaseCallback = undefined;
          return undefined;
        }
        if (command === "cancel_ocr") return undefined;
        if (command === "working_receptions_load") {
          window.__navWorkingReads++;
          return structuredClone(working);
        }
        if (command === "working_receptions_replace") {
          assertWorkingPayload(args.orders);
          working=structuredClone(args.orders);
          window.__navWorkingWrites++;
          if(sessionStorage.getItem("ci-working-restart")==="1")
            sessionStorage.setItem(workingKey,JSON.stringify(working));
          return;
        }
        if (command === "hub_notifications_list")
          return structuredClone(storedHubNotices);
        if (command === "hub_notifications_add") {
          const notice=structuredClone(args.notice);
          const last=storedHubNotices[0];
          if (!last || last.title !== notice.title ||
              last.detail !== notice.detail || last.filename !== notice.filename)
            storedHubNotices=[notice,...storedHubNotices].slice(0,100);
          return structuredClone(storedHubNotices);
        }
        if (command === "hub_notifications_mark_read") {
          storedHubNotices=storedHubNotices.map(n=>
            n.id===args.id ? {...n,read:true} : n);
          return structuredClone(storedHubNotices);
        }
        if (command === "hub_notifications_clear") {
          storedHubNotices=[];
          return [];
        }
        if (command === "startup_status")
          return { phase: "READY", attempts: 1, isTest: false };
        if (command === "startup_metrics")
          return { windowShownMs: null, databaseMs: 1, dataMs: null, readyMs: 1 };
        if (command === "workspace_mode") return false;
        if (command === "business_core_call" &&
            ((args?.domain === "rules" && args.operation === "read_shipments") ||
             (args?.domain === "output" && args.operation === "review_export_sender")))
          return window.__shipmentReadMock(args.operation,args.payload);
        if (command === "business_core_call" &&
            args?.domain === "catalog_clients" &&
            ["management_products","classified_products"].includes(args.operation)) {
          // Rust owns product filtering in production. The mock returns IDs
          // only, so the real ProductManager must still render state products.
          const {state:catalog,category="",brand="",query="",missing=false}=args.payload;
          const needle=query.trim().toLocaleLowerCase();
          window.__navNativeCatalogReads=(window.__navNativeCatalogReads??0)+1;
          return (catalog.products??[]).filter(p=>
            !p.deletedAt && p.active!==false &&
            !p.supersededBy && p.variants?.length &&
            (!category||p.category===category||p.categoryId===category) &&
            (!brand||p.brandId===brand) &&
            (!needle||[p.name,p.subtitle,p.code,p.modelKey].some(v=>
              String(v??"").toLocaleLowerCase().includes(needle))) &&
            (!missing||p.variants.some(v=>
              v.wholesale==null||v.semi==null||v.retail==null))
          ).map(p=>p.id);
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "shipping_read") {
          const input=args.payload.state,sh=input.shipping??{groups:[],productRules:{},combinations:[]};
          const effective=(input.products??[]).map(product=>{
            const group=sh.groups?.find(g=>g.id===product.shippingGroupId&&!g.deletedAt)??null;
            const rule=group?.current??sh.productRules?.[product.id]??null;
            return {productId:product.id,group,rule,
              editableRule:rule?structuredClone(rule):null};
          });
          return {effective,groups:(sh.groups??[]).filter(g=>!g.deletedAt).map(g=>({
            id:g.id,editableRule:structuredClone(g.current)})),
            combinations:(sh.combinations??[]).map(c=>({id:c.id,current:!!c.active}))};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "apply_shipping_action" &&
            args.payload?.action === "product_freight_view") {
          const input=args.payload.state,sh=input.shipping??{groups:[],productRules:{}};
          const views=Object.fromEntries((input.products??[]).map(product=>{
            const group=sh.groups?.find(g=>g.id===product.shippingGroupId&&!g.deletedAt)??null;
            const rule=group?.current??sh.productRules?.[product.id]??null;
            return [product.id,{group:group?{id:group.id,name:group.name}:null,
              rule:rule?structuredClone(rule):null,
              editableRule:rule?structuredClone(rule):null}];
          }));
          window.__navRustProductFreightReads=(window.__navRustProductFreightReads??0)+1;
          return {views};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "apply_shipping_action" &&
            args.payload?.action === "default_product_rule") {
          return {rule:{version:args.payload.versionId,at:args.payload.now,
            maxBundle:null,maxConfirmed:false,fees:{},perItem:null,notes:""}};
        }
        if (command === "business_core_call" && args?.domain === "catalog_clients" &&
            args.operation === "preview_registration_rows") {
          // The UI test exercises ExcelJS input -> native preview IPC ->
          // on-screen review. A missing category is deliberately HOLD, not
          // an automatically approved synthetic product for registration.
          const {state:input,rows=[],fingerprint}=args.payload;
          window.__navRustRegistrationPreviews=(window.__navRustRegistrationPreviews??0)+1;
          return {fingerprint,revision:input.revision??0,
            rows:rows.map(row=>({
              row:row.row,values:structuredClone(row.values),
              status:"HOLD",errors:["카테고리 확인이 필요합니다."],
              duplicateIds:[],
            }))};
        }
        if (command === "business_core_call" && args?.domain === "catalog_clients" &&
            args.operation === "alias_problems") return [];
        if (command === "business_core_call" && args?.domain === "catalog_clients" &&
            args.operation === "validate_model_groups") {
          if (!args.payload?.state?.products) throw Error("검증할 모델군 데이터가 없습니다.");
          return {valid:true};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            ["validate_automatic_templates","validate_provisional_product_notices"].includes(args.operation))
          return {valid:true};
        if (command === "business_core_call" && args?.domain === "catalog_clients" &&
            args.operation === "upsert_brand") {
          // Mirror catalog_clients/brands.rs:upsert_brand. A string of aliases
          // is INPUT only; Rust returns a normalized array and evidenceUrl.
          // Sending the input string back to React crashes b.aliases.join().
          const {state:input,editing,id,name,korean,aliases,evidence}=args.payload;
          const brandId=editing||id;
          if(!brandId || !name?.trim()) throw Error("브랜드 공식명을 입력하세요.");
          const evidenceUrl=(evidence??"").trim();
          let parsed;
          try{parsed=new URL(evidenceUrl);}catch{throw Error("브랜드 확인 근거는 HTTPS URL이어야 합니다.");}
          if(parsed.protocol!=="https:"||!parsed.hostname||parsed.username||parsed.password)
            throw Error("브랜드 확인 근거는 HTTPS URL이어야 합니다.");
          const normalized=(x)=>x.normalize("NFKC").trim().toLowerCase().replace(/\\s+/g," ");
          const byAlias=new Map();
          for(const term of (aliases??"").split(",")){
            const trimmed=term.trim();
            if(trimmed)byAlias.set(normalized(trimmed),trimmed);
          }
          const record={id:brandId,name:name.trim(),korean:(korean??"").trim(),
            aliases:[...byAlias.values()],evidenceUrl};
          const next=structuredClone(input);
          next.brands=(next.brands??[]).filter(b=>!editing||b.id!==editing);
          const terms=[record.name,record.korean,...record.aliases]
            .filter(Boolean).map(normalized);
          for(const existing of next.brands){
            const used=[existing.name,existing.korean,...(existing.aliases??[])]
              .filter(Boolean).map(normalized);
            if(terms.some(term=>used.includes(term)))
              throw Error("브랜드 공식명, 한글명 또는 검색 별칭이 다른 브랜드와 중복됩니다.");
          }
          next.brands.push(record);
          window.__navRustBrandUpserts=(window.__navRustBrandUpserts??0)+1;
          return {state:next};
        }
        if (command === "business_core_call" && args?.domain === "catalog_clients" &&
            args.operation === "save_alias") {
          const {state:input,record}=args.payload;
          if (!record?.text?.trim()||!record?.productId)
            throw Error("별칭/상품 연결이 누락되었습니다.");
          const next=structuredClone(input);
          const index=next.aliases.findIndex(row=>row.id===record.id);
          if(index>=0)next.aliases[index]=structuredClone(record);
          else next.aliases.push(structuredClone(record));
          return {state:next};
        }
        if (command === "business_core_call" && args?.domain === "catalog_clients" &&
            args.operation === "upsert_product_from_editor") {
          const {state:input,product}=args.payload;
          if (!product?.id || !product.name?.trim())
            throw Error("테스트 상품 정보가 불완전합니다.");
          const next=structuredClone(input);
          const index=next.products.findIndex(row=>row.id===product.id);
          const updated=structuredClone(product);
          if(index<0) next.products.push(updated);
          else next.products[index]=updated;
          window.__navRustProductUpserts=(window.__navRustProductUpserts??0)+1;
          return {state:next};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "apply_shipping_action" &&
            args.payload?.action === "assign_products") {
          const {state:input,assignments}=args.payload;
          const next=structuredClone(input);
          for (const [id,group] of Object.entries(assignments)) {
            const product=next.products.find(row=>row.id===id);
            if(!product) throw Error("배송 그룹 상품 누락: "+id);
            if(group) product.shippingGroupId=group;
            else delete product.shippingGroupId;
          }
          window.__navRustShippingAssignments=(window.__navRustShippingAssignments??0)+1;
          return {state:next};
        }
        if (command === "business_core_call" && args?.domain === "catalog_clients" &&
            args.operation === "upsert_client") {
          // Real application calls Rust upsert_client, then commits the
          // authoritative candidate through exactly one state_save.
          const {state:input,client}=args.payload;
          const next=structuredClone(input);
          const index=next.clients.findIndex(row=>row.id===client.id);
          const candidate=structuredClone(client);
          if (index<0) next.clients.push(candidate);
          else next.clients[index]=candidate;
          window.__navRustClientUpserts=(window.__navRustClientUpserts??0)+1;
          return {state:next};
        }
        if (command === "business_core_call" && args?.domain === "catalog_clients" &&
            args.operation === "client_candidates") {
          const {clients=[],query=""}=args.payload;
          const needle=query.trim().toLocaleLowerCase();
          const ids=clients.filter(c=>!c.deletedAt &&
            (!needle||[c.name,c.displayName,c.phone,c.mobile].some(v=>
              String(v??"").toLocaleLowerCase().includes(needle)))).map(c=>c.id);
          return {ids,suggestedIds:[]};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "list_order_history_view") {
          // The navigation fixture tests the native history screen's empty
          // search state; authoritative history filtering lives in Rust.
          const {query=""}=args.payload??{};
          window.__navNativeHistoryReads=(window.__navNativeHistoryReads??0)+1;
          if (query.includes("__CI_EMPTY_ORDER__")) return [];
          return [];
        }
        if (command === "business_core_call" && args?.domain === "output" &&
            args.operation === "render_correction_summaries") return {records:[]};
        // Native read fixtures for the explicitly synthetic modal scenarios.
        if (command === "business_core_call" && args?.domain === "catalog_clients" &&
            args.operation === "resolution_product_candidates") return [];
        if (command === "business_core_call" && args?.domain === "catalog_clients" &&
            args.operation === "suggest_group_representative") return null;
        if (command === "business_core_call" && args?.domain === "catalog_clients" &&
            args.operation === "search_products_with_urls") {
          const {state:catalog,query=""}=args.payload;
          const needle=query.trim().toLocaleLowerCase();
          const rows=(catalog.products??[]).filter(p=>p.active!==false&&!p.deletedAt&&
            !p.supersededBy&&p.catalog!=="DEMO"&&p.variants?.length&&
            !p.variants.some(v=>v.source==="DEMO")&&
            (!needle||[p.name,p.subtitle,p.code,p.modelKey].some(v=>String(v??"").toLocaleLowerCase().includes(needle))));
          return {ids:rows.map(p=>p.id),detailLinkIds:rows.filter(p=>p.variants[0]?.url).map(p=>p.id)};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "apply_retail_action" && args.payload?.action === "new_retail_order") {
          const {orderId,recipientId,now}=args.payload;
          window.__navRetailDraftId=orderId;
          return {order:{id:orderId,clientId:"",raw:"",channel:"카카오톡",
            recipients:[{id:recipientId,name:"",address:"",mobile:"",phone:"",note:"",
              items:[],dispatchOrigin:"FACTORY"}],shippingFee:null,applyVat:false,vatAmount:null,
            status:"RECEIVED",notified:false,paid:false,postpaidApproved:false,freightCode:"010",
            createdAt:now,updatedAt:now,orderType:"RETAIL",receptionVersion:1}};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "apply_retail_action" && args.payload?.action === "retail_preflight" &&
            args.payload.draft?.id===window.__navRetailDraftId) {
          const row=args.payload.draft.recipients[0];
          if(row.name||row.address||row.mobile||row.phone||row.items.length)
            throw Error("Retail modal fixture only covers an empty draft");
          window.__navRetailPreflight=(window.__navRetailPreflight??0)+1;
          return {delivery:[{recipientId:row.id,name:false,address:false,contact:false,product:false,quantity:false}],
            senderIssues:[],issues:["수취인 정보 및 품목 입력 필요"]};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "order_issues_with_actions" &&
            args.payload.order?.id==="ci-modal-manual") {
          window.__navManualIssueReads=(window.__navManualIssueReads??0)+1;
          return {issues:[]};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "delivery_requirements_with_messages" &&
            args.payload.rows?.length===1 && args.payload.rows[0].id==="ci-store-recipient") {
          window.__navManualDeliveryReads=(window.__navManualDeliveryReads??0)+1;
          return {results:[{recipientId:"ci-store-recipient",name:true,address:false,contact:true,product:false,quantity:true}]};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "apply_manual_classification" &&
            args.payload?.action === "manual_quantity_status") {
          const rows=args.payload.model?.rows;
          if(!Array.isArray(rows)||rows.length!==1||rows[0].id!=="ci-store-recipient")
            throw Error("Manual quantity fixture does not cover this model");
          const valid=i=>Number.isSafeInteger(i.quantity)&&i.quantity>0&&i.quantityConfirmed!==false;
          const items=rows.flatMap(row=>row.items.map(item=>({
            recipientId:row.id,itemId:item.id,valid:valid(item)
          })));
          const pending=rows.some(row=>row.items.some(item=>
            (Boolean(item.productId)||Boolean(item.name?.trim()))&&!valid(item)));
          window.__navManualQuantityReads=(window.__navManualQuantityReads??0)+1;
          return {pending,items};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "apply_manual_classification" &&
            args.payload?.action === "initial_manual") {
          // Mirror manual_draft.rs::initial. The actual ManualClassification
          // screen deliberately does NOT render its grid before native IPC
          // initializes rows, evidence blocks and assignment ordering.
          const order=args.payload.order;
          if(order.confirmedAt)
            throw Error("정식 주문은 수동 분류로 변경할 수 없습니다.");
          const raw=order.analysisRaw??order.raw??"";
          const rows=structuredClone(order.recipients??[]);
          const spans=[];
          for(const recipient of rows){
            spans.push(...(recipient.sources??[]));
            for(const item of recipient.items??[])spans.push(...(item.sources??[]));
          }
          for(const evidence of order.analysisEvidence??[]){
            spans.push({...evidence,field:evidence.kind,
              targetId:evidence.itemId??evidence.recipientId??order.id});
          }
          spans.sort((a,b)=>(a.start??Infinity)-(b.start??Infinity)||
            (b.end??0)-(a.end??0));
          const blocks=[];
          for(const span of spans){
            const start=span.start,end=span.end;
            if(!Number.isInteger(start)||!Number.isInteger(end)||
                start<0||end<=start||end>raw.length||
                blocks.some(block=>start<block.end&&end>block.start))continue;
            blocks.push({...span,id:start+":"+end,text:raw.slice(start,end)});
          }
          const assignments={};
          if(order.manualClassification){
            Object.assign(assignments,structuredClone(order.manualClassification.assignments??{}));
          }
          const model={rows,blocks:order.manualClassification?.blocks??blocks,assignments};
          window.__navRustManualInitializations=(window.__navRustManualInitializations??0)+1;
          return {model,assignmentOrder:Object.keys(assignments)};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "apply_workflow_action" &&
            args.payload?.action === "record_actual_freight") {
          // Corresponds to workflow.rs::record_actual_freight. The real
          // workflow queue must receive an updated shipment snapshot before
          // its existing revision-checked onSave can persist the change.
          const {state:input,shipmentId,origin,value}=args.payload;
          if(!["FACTORY","STORE"].includes(origin) ||
              (value!==null&&(!Number.isSafeInteger(value)||value<0)))
            throw Error("실제 운임은 0 이상의 원 단위 정수로 입력하세요.");
          const updated=structuredClone(input);
          const ship=updated.workflow?.shipments.find(row=>row.id===shipmentId);
          if(!ship)throw Error("배송 건을 확인하세요.");
          const order=updated.orders.find(row=>row.id===ship.orderId);
          const recipient=order?.recipients.find(row=>row.id===ship.recipientId);
          if(!recipient)throw Error("수취인 정보를 확인하세요.");
          const before=Object.hasOwn(ship.actualFreight??{},origin)
            ? ship.actualFreight[origin] : recipient.actualFreight??null;
          if(before===value)return {state:updated,unchanged:true};
          ship.actualFreight={...(ship.actualFreight??{}),[origin]:value};
          window.__navRustFreightWrites=(window.__navRustFreightWrites??0)+1;
          return {state:updated,unchanged:false};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "analyze_factory_reply") {
          // Review-only synthetic Excel fixture. The native UI must render a
          // HOLD preview, never an automatically approved shipment. The real
          // Rust matching tests run separately; this only mocks its IPC shape.
          const {id,filename,sourceRows=[]}=args.payload;
          window.__navRustFactoryReplyPreviews=(window.__navRustFactoryReplyPreviews??0)+1;
          return {
            reply:{id,filename,sourceRowCount:sourceRows.length},
            rows:sourceRows.map(row=>({
              row:row.row,name:row.name,tracking:row.tracking,
              actual:/^\\d+$/.test(row.rawFreight??"")?Number(row.rawFreight):null,
              applied:false,issue:"합성 UI 검사: 직원 확인 필요",
            })),
            applied:0,held:sourceRows.length,
          };
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "factory_reply_review_statuses") return {reviews:[]};
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "finalize_billing_history")
          return {state:structuredClone(args.payload.state)};
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "apply_reception_action" &&
            args.payload?.action === "replace_reception") {
          // Match reception_operations.rs:replace_reception. OCR must use the
          // real React -> native IPC path; the mock is only the Rust response.
          const {order,raw,now}=args.payload;
          if(order.confirmedAt)throw Error("확정된 발주 원문은 변경할 수 없습니다.");
          if(raw.length>100000)throw Error("발주 원문은 100,000자 이내로 붙여넣어 주세요.");
          const next={
            id:order.id,clientId:raw.trim()?order.clientId:"",
            raw,channel:"카카오톡",recipients:[],shippingFee:null,
            applyVat:false,vatAmount:null,status:"RECEIVED",
            notified:false,paid:false,postpaidApproved:false,
            freightCode:"010",createdAt:order.createdAt,updatedAt:now,
            orderType:order.orderType??"AGENCY",receptionVersion:1,
          };
          if(raw.trim() && order.clientSnapshot!==undefined)
            next.clientSnapshot=structuredClone(order.clientSnapshot);
          window.__navNativeOcrReplacements=(window.__navNativeOcrReplacements??0)+1;
          return {order:next};
        }
        if (command === "business_core_call" && args?.domain === "rules" &&
            args.operation === "apply_reception_action" &&
            args.payload?.action === "persisted_reception_state")
          return {state:structuredClone(args.payload.state)};
        if (command === "state_load") {
          if (window.__nextLoadMustFail) {
            window.__nextLoadMustFail = false;
            window.__postSaveReadFaultObserved = true;
            throw Error("Injected post-save state_load failure");
          }
          return structuredClone(current);
        }
        if (command === "dock_status_native") return { active: false, mode: "ORIGINAL", ratio: 0.8 };
        if (command === "state_save") {
          if ((args.state.revision ?? 0) !== (current.revision ?? 0))
            throw Error("Mock rejected stale revision");
          current = structuredClone(args.state);
          current.revision = (current.revision ?? 0) + 1;
          saveLog.push({type:"state_save", revision:current.revision, state:structuredClone(current)});
          if (window.__injectPostSaveReadFailure) {
            window.__nextLoadMustFail = true;
            window.__injectPostSaveReadFailure = false;
          }
          return structuredClone(current);
        }
        if (command === "settings_patch") {
          // This is still one revision-checked persistence operation. Rust
          // validators are invoked separately above by the React editor.
          for(const [key,value] of Object.entries(args.changes??{})){
            const expected=args.expected?.[key];
            const original=current.settings[key];
            const semantic=v=>JSON.stringify(v??null,
              (_k,x)=>x&&typeof x==="object"&&!Array.isArray(x)
                ? Object.fromEntries(Object.entries(x).sort(([a],[b])=>a.localeCompare(b)))
                : x);
            if(semantic(original)!==semantic(expected) &&
               semantic(original)!==semantic(value))
              throw Error("실제 저장 시 동시 변경 충돌: "+key);
          }
          current.settings={...current.settings,...structuredClone(args.changes)};
          current.revision=(current.revision??0)+1;
          saveLog.push({type:"settings_patch",revision:current.revision,
            changes:structuredClone(args.changes)});
          return structuredClone(current);
        }
        if (command === "capture_ocr") {
          window.__navOcrCalls.push("capture");
          navOcrPhaseCallback?.({
            event: "bando-ocr-phase", id: 1, payload: "recognizing",
          });
          return { text:"검증 발주 원문 709B 2개",
            imageDataUrl: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScL/nwAAAABJRU5ErkJggg==",
            width:1,height:1 };
        }
        if (command === "backup_create") return "C:\\BANDO_CI\\navigation-backup.sqlite";
        if (command === "product_image") return null;
        if (command === "business_core_call") return window.__nativeBusinessFixture(args);
        throw Error("Unexpected navigation-test IPC: " + command);
      },
    };
  }, {initial:navFixture});
  const auditModalLayout=async(dialog,name)=>{
    const measured=await dialog.evaluate(el=>{
      const panel=el.querySelector(":scope > .modal");
      const head=panel?.querySelector(":scope > header");
      const title=head?.querySelector("h2"),close=head?.querySelector("button");
      const fields=panel?.querySelector(".modal-fields");
      // Product and client editors intentionally scroll a nested body while
      // pinning their footer; generic modals scroll the fieldset itself.
      const scrollOwner=panel?.querySelector(".client-editor-body, .product-detail-body")??fields;
      const box=(node)=>node?.getBoundingClientRect();
      const p=box(panel),f=box(fields),h=box(head);
      return {titleSize:title?Number.parseFloat(getComputedStyle(title).fontSize):0,
        closeHeight:close?Math.round(box(close).height):0,
        panelTop:p?Math.round(p.top):-1,panelBottom:p?Math.round(p.bottom):-1,
        fieldsBottom:f?Math.round(f.bottom):-1,headerBottom:h?Math.round(h.bottom):-1,
        viewport:window.innerHeight,scroll:scrollOwner?getComputedStyle(scrollOwner).overflowY:"",
        scrollOwner:scrollOwner?.className??"",panelPadding:panel?getComputedStyle(panel).paddingLeft:"",
        width:p?Math.round(p.width):0};
    });
    assert.ok(measured.titleSize>=17 && measured.titleSize<=20,
      name+" title is not using common modal typography: "+JSON.stringify(measured));
    assert.ok(measured.closeHeight>=28 && measured.closeHeight<=36,
      name+" close control is not compact: "+JSON.stringify(measured));
    assert.ok(measured.panelTop>=0 && measured.panelBottom<=measured.viewport+1,
      name+" panel clipped by viewport: "+JSON.stringify(measured));
    assert.ok(measured.fieldsBottom<=measured.panelBottom+1,
      name+" form fields extend below modal: "+JSON.stringify(measured));
    assert.ok(measured.scroll==="auto" || measured.scroll==="scroll",
      name+" fields do not own their scroll: "+JSON.stringify(measured));
    console.log("MODAL_UI_GEOMETRY",name,JSON.stringify(measured));
  };
  const navMenu = navPage.getByRole("navigation", { name: "업무 메뉴" });
  const leave = navPage.getByRole("dialog", {name:"변경사항 저장"});
  let saveDialogCascadeSampled=false;
  const checkPrompt = async (context) => {
    await leave.waitFor();
    if(!saveDialogCascadeSampled){
      const savedInline=await navPage.evaluate(()=>{
        const root=document.documentElement;
        const previous=root.style.getPropertyValue("--kakao-reserved-width");
        root.style.setProperty("--kakao-reserved-width","320px");
        return previous;
      });
      try{
        const placement=await leave.evaluate(el=>{
          const r=el.getBoundingClientRect();
          return {center:Math.round(r.left+r.width/2),width:Math.round(r.width),
            viewport:window.innerWidth};
        });
        const expectedCenter=320+(placement.viewport-320)/2;
        assert.ok(Math.abs(placement.center-expectedCenter)<=2,
          "Decision modal disregards Kakao-reserved width: "+JSON.stringify({placement,expectedCenter}));
        console.log("PASS: decision dialog centers in app workspace excluding reserved Kakao panel",JSON.stringify(placement));
      } finally {
        await navPage.evaluate((previous)=>{
          if(previous)document.documentElement.style.setProperty("--kakao-reserved-width",previous);
          else document.documentElement.style.removeProperty("--kakao-reserved-width");
        },savedInline);
      }
      await sampleCascade("저장 확인 모달");
      saveDialogCascadeSampled=true;
    }
    for (const action of ["저장","저장 안 함","취소"])
      assert.equal(await leave.getByRole("button",{name:action,exact:true}).count(),1,
        context + " missing " + action);
    const decision=await leave.evaluate(el=>{
      const heading=el.querySelector("h2"),body=el.querySelector("p");
      const buttons=[...el.querySelectorAll(".dialog-actions button")];
      const bounds=el.getBoundingClientRect();
      return {titleFont:heading?parseFloat(getComputedStyle(heading).fontSize):0,
        bodyFont:body?parseFloat(getComputedStyle(body).fontSize):0,
        buttonHeights:buttons.map(button=>Math.round(button.getBoundingClientRect().height)),
        buttonFonts:buttons.map(button=>parseFloat(getComputedStyle(button).fontSize)),
        top:Math.round(bounds.top),bottom:Math.round(bounds.bottom),viewport:window.innerHeight};
    });
    assert.equal(decision.titleFont,18,"Decision title must match edit-modal title: "+JSON.stringify(decision));
    assert.equal(decision.bodyFont,13,"Decision body should use shared 13px text: "+JSON.stringify(decision));
    assert.ok(decision.buttonHeights.every(height=>height>=30 && height<=40),
      "Decision action button dimensions differ: "+JSON.stringify(decision));
    assert.ok(decision.top>=0&&decision.bottom<=decision.viewport,
      "Decision dialog extends beyond viewport: "+JSON.stringify(decision));
  };
  const mockState = () => navPage.evaluate(() => window.__navSaved());
  // UI contract audit at desktop width: all primary headings and search controls
  // must share the same dimensions, font, border and placement.
  await navPage.goto(url);
  // No-order receipt placeholder must not regress to 12px centred legacy text.
  const receiptEmpty=navPage.locator(".receipt-panel-content > .detail-empty").first();
  await receiptEmpty.waitFor();
  const receiptEmptyStyle=await receiptEmpty.evaluate(element=>{
    const style=getComputedStyle(element),rect=element.getBoundingClientRect();
    return {font:parseFloat(style.fontSize),align:style.textAlign,
      color:style.color,height:Math.round(rect.height),text:(element.textContent??"").trim()};
  });
  assert.equal(receiptEmptyStyle.align,"left",
    "Receipt placeholder must align with ordinary content: "+JSON.stringify(receiptEmptyStyle));
  assert.ok(receiptEmptyStyle.font >= 13 && receiptEmptyStyle.font <= 15,
    "Receipt placeholder should not use superseded 12px font: "+JSON.stringify(receiptEmptyStyle));
  console.log("PASS: receipt detail placeholder uses readable left-aligned empty state",JSON.stringify(receiptEmptyStyle));
  const layoutSamples=[];
  const styleProbe=[];
  const cascadeSources=auditCSS().crossFileConflicts.map(([key,records])=>({
    key,selector:records[0].selector,property:records[0].property,
    context:records[0].context,files:records.map(record=>record.path),
    values:records.map(record=>record.value),
  }));
  const cascadeSeen=new Map();
  const sampleCascade = async (screen) => {
    const matched=await navPage.evaluate((candidates) => {
      const activeContext=(context)=>{
        if(context==="base")return true;
        return context.split(" / ").every(rule=>{
          if(rule.startsWith("@media "))return window.matchMedia(rule.slice(7).trim()).matches;
          if(rule.startsWith("@supports "))return CSS.supports(rule.slice(10).trim());
          return false;
        });
      };
      const findings=[];
      for(const candidate of candidates){
        if(!activeContext(candidate.context))continue;
        try{
          // querySelectorAll cannot select pseudo-elements; resolve their owning
          // DOM element and ask getComputedStyle for the pseudo-element directly.
          const match=candidate.selector.match(/(::[a-z-]+)$/);
          const pseudo=match?.[1]??null;
          const selector=pseudo ? candidate.selector.slice(0,-pseudo.length) : candidate.selector;
          const elements=[...document.querySelectorAll(selector)].filter(element=>{
            const style=getComputedStyle(element);
            return style.display!=="none" && element.getBoundingClientRect().width>0;
          });
          if(!elements.length)continue;
          findings.push({key:candidate.key,count:elements.length,
            actual:(pseudo ? getComputedStyle(elements[0],pseudo) : getComputedStyle(elements[0]))
              .getPropertyValue(candidate.property).trim(),
            example:elements[0].tagName.toLowerCase()+
              (typeof elements[0].className==="string" ? "."+elements[0].className.trim().replace(/\s+/g,".").slice(0,100) : "")+(pseudo??"")});
        }catch{
          findings.push({key:candidate.key,unsupportedSelector:true});
        }
      }
      return findings;
    }, cascadeSources);
    for(const row of matched){
      const current=cascadeSeen.get(row.key)||{screens:new Set(),count:0,actual:new Set(),example:row.example??""};
      current.screens.add(screen);
      current.count=Math.max(current.count,row.count||0);
      if(row.actual)current.actual.add(row.actual);
      if(row.unsupportedSelector)current.unsupportedSelector=true;
      cascadeSeen.set(row.key,current);
    }
  };
  const samplePageStyle = async (name) => {
    const metrics = await navPage.locator(".management-container").evaluate((root) => {
      const capture = (query, limit=4) => [...root.querySelectorAll(query)].filter((element)=>{
        const style=getComputedStyle(element);
        return style.display!=="none" && element.getBoundingClientRect().width>0;
      }).slice(0,limit).map((element)=>{
        const css=getComputedStyle(element),box=element.getBoundingClientRect();
        return {tag:element.tagName.toLowerCase(),className:typeof element.className==="string"?element.className.slice(0,100):"",
          text:(element.textContent??"").trim().replace(/\\s+/g," ").slice(0,45),
          font:css.fontSize,line:css.lineHeight,height:Math.round(box.height),
          paddingY:css.paddingTop+"/"+css.paddingBottom,
          marginY:css.marginTop+"/"+css.marginBottom,
          color:css.color,background:css.backgroundColor,
          overflow:css.overflow,wrap:css.whiteSpace};
      });
      return {headings:capture(".page-heading h1"),subheadings:capture("h2",2),
        fields:capture(".field > .field-label, .field > label",3),
        buttons:capture(".page-heading button, .management-search-toolbar > button",4),
        inputs:capture(".management-search-field input, .field input",3),
        tableCells:capture("table.management-data-table tbody td",3),
        empties:capture(".empty-state, .detail-empty, .empty",3)};
    });
    styleProbe.push({name,...metrics});
    await sampleCascade(name);
  };
  await sampleCascade("접수 / 기본 화면");
  const views=[
    ["주문 내역","주문 검색"],
    ["엑셀 관리","엑셀 목록 검색"],
    ["일일 결산",null],
    ["상품 관리","상품 검색"],
    ["운임 관리","상품별 운임 검색"],
    ["거래처 관리","거래처 관리 검색"],
    ["설정",null],
  ];
  for(const [label,searchLabel] of views){
    await navMenu.getByRole("button",{name:label,exact:true}).click();
    const heading=navPage.locator(".management-container .page-heading h1").first();
    await heading.waitFor();
    const metrics=await heading.evaluate((h)=>{
      const style=getComputedStyle(h),rect=h.getBoundingClientRect();
      const parent=document.querySelector(".management-container");
      return {text:h.textContent?.trim(),size:style.fontSize,left:Math.round(rect.left),
        relativeLeft:Math.round(rect.left-(parent?.getBoundingClientRect().left??0))};
    });
    assert.equal(metrics.text,label,"Wrong title on "+label);
    assert.ok(Math.abs(Number.parseFloat(metrics.size)-20)<2,"Inconsistent title font: "+JSON.stringify(metrics));
    await samplePageStyle(label);
    if(["엑셀 관리","상품 관리","거래처 관리","운임 관리","설정"].includes(label)){
      const tabs = await navPage.locator(".management-tabbar").first().evaluate(bar=>{
        const rect=bar.getBoundingClientRect();
        const buttons=[...bar.querySelectorAll(":scope > button")];
        const widths=buttons.map(b=>b.getBoundingClientRect().width);
        const title=bar.closest(".shipping-manager")?.querySelector(".page-heading");
        const stats=bar.closest(".shipping-manager")?.querySelector(".shipping-stats");
        const css=getComputedStyle(bar);
        return {
          display:css.display,columns:css.gridAutoColumns,width:rect.width,
          workWidth:bar.parentElement.getBoundingClientRect().width,
          widths,scrollWidth:bar.scrollWidth,clientWidth:bar.clientWidth,
          titleAbove:!title||title.getBoundingClientRect().bottom<=rect.top,
          statsBelow:!stats||stats.getBoundingClientRect().top>=rect.bottom
        };
      });
      assert.ok(["grid","inline-grid"].includes(tabs.display),
        "Shared management tabbar must use its compact grid layout: "+label);
      assert.ok(tabs.width<=tabs.workWidth+1,
        "Management tabs escaped workspace: "+JSON.stringify({label,tabs}));
      assert.ok(tabs.widths.length>=2,"Missing tab controls: "+label);
      assert.ok(Math.max(...tabs.widths)-Math.min(...tabs.widths)<1.5,
        "Tab buttons must be equally sized: "+JSON.stringify({label,tabs}));
      assert.ok(tabs.titleAbove&&tabs.statsBelow,
        "Freight layout must be title, tabs, then summary: "+JSON.stringify({label,tabs}));
      console.log("PASS: COMPACT_EQUAL_TABS",label,JSON.stringify(tabs));
    }
    if(label==="설정"){
      const settingSections=await navPage.locator(".settings > div:not([hidden]) .settings-help-heading")
        .evaluateAll((headings)=>headings.map(h=>{
          const style=getComputedStyle(h);
          return {text:h.textContent?.trim().slice(0,28),
            marginTop:parseFloat(style.marginTop),marginBottom:parseFloat(style.marginBottom)};
        }));
      assert.ok(settingSections.length>=2,
        "Settings heading audit did not find the section hierarchy");
      assert.ok(settingSections.every(h=>h.marginTop<=16),
        "Legacy settings heading gap exceeds standard rhythm: "+JSON.stringify(settingSections));
      console.log("PASS: settings section headings use shared compact spacing",JSON.stringify(settingSections));
    }
    if(searchLabel){
      const input=navPage.getByRole("textbox",{name:searchLabel,exact:true});
      const search=await input.evaluate((element)=>{
        const inputStyle=getComputedStyle(element);
        const field=element.closest(".management-search-field");
        const rect=element.getBoundingClientRect();
        return {height:Math.round(rect.height),width:Math.round(rect.width),
          background:inputStyle.backgroundColor,round:inputStyle.borderRadius,
          font:inputStyle.fontSize,paddingLeft:inputStyle.paddingLeft,
          tool:!!field,icon:!!field?.querySelector(".management-search-icon")};
      });
      assert.ok(search.tool && search.icon,"Shared search missing on "+label);
      assert.ok(search.width>=180,"Unexpectedly narrow search: "+JSON.stringify(search));
      if(["엑셀 관리","상품 관리","거래처 관리"].includes(label)){
        const owned=await input.evaluate(element=>{
          const tableOwner=element.closest(".excel-list-panel, .product-prices, .client-list-panel");
          const tabs=document.querySelector(".management-container .management-tabbar");
          const ownerRect=tableOwner?.getBoundingClientRect();
          const tabsRect=tabs?.getBoundingClientRect();
          return {owner:tableOwner?.className ?? null,belowTabs:!!ownerRect&&!!tabsRect&&ownerRect.top>=tabsRect.bottom,
            inside:!!tableOwner,searchInside:tableOwner?.contains(element)??false};
        });
        assert.ok(owned.inside&&owned.searchInside&&owned.belowTabs,
          "Management list search must sit inside its table section, below tabs: "+JSON.stringify({label,owned}));
        if(["상품 관리","거래처 관리"].includes(label)){
          const actionAudit=await navPage.locator(".management-section-actions").first().evaluate(group=>{
            const bounds=group.getBoundingClientRect();
            const tabs=document.querySelector(".management-container .management-tabbar")?.getBoundingClientRect();
            const pageTitle=document.querySelector(".management-container .page-heading")?.getBoundingClientRect();
            return {buttons:group.querySelectorAll("button").length,belowTabs:!!tabs&&bounds.top>=tabs.bottom,
              belowTitle:!!pageTitle&&bounds.top>=pageTitle.bottom};
          });
          assert.ok(actionAudit.belowTabs&&actionAudit.belowTitle&&actionAudit.buttons===(label==="상품 관리"?3:2),
            "Tab-specific actions must appear below the page title and tabs: "+JSON.stringify({label,actionAudit}));
        }
        console.log("PASS: MANAGEMENT_SECTION_OWNERSHIP",label,JSON.stringify(owned));
      }
      layoutSamples.push({label,search,heading:metrics});
    }else layoutSamples.push({label,heading:metrics});
  }
  // Child-tab samples use the same real browser and keep the draft state untouched.
  // Their computed metrics reveal overrides hidden by top-level-only snapshots.
  await navMenu.getByRole("button",{name:"상품 관리"}).click();
  for(const label of ["상품 목록","카테고리 관리","모델군 관리","별칭 관리","브랜드 관리"]){
    await navPage.getByRole("navigation",{name:"상품 관리 메뉴"}).getByRole("button",{name:label,exact:true}).click();
    await samplePageStyle("상품 관리 / "+label);
    if(label==="별칭 관리" || label==="브랜드 관리"){
      const rootSelector=label==="별칭 관리" ? ".alias-manager" : ".registry-brand-manager";
      const titleLayout=await navPage.locator(rootSelector).evaluate(root=>{
        const h2=root.querySelector(":scope > h2"),intro=root.querySelector(":scope > p");
        const hs=h2?getComputedStyle(h2):null,ps=intro?getComputedStyle(intro):null;
        return {title: h2?.textContent?.trim(),bottom:hs?parseFloat(hs.marginBottom):-1,
          introTop:ps?parseFloat(ps.marginTop):-1};
      });
      assert.equal(titleLayout.bottom,0,
        "Legacy card heading has excessive spacing: "+JSON.stringify(titleLayout));
      assert.ok(titleLayout.introTop>=0 && titleLayout.introTop<=8,
        "Registry introduction spacing differs from management hierarchy: "+JSON.stringify(titleLayout));
      console.log("PASS: registry heading and introduction rhythm",label,JSON.stringify(titleLayout));
    }
  }
  await navMenu.getByRole("button",{name:"운임 관리"}).click();
  for(const label of ["상품별 기본 운임","동급 배송 그룹 지정","동급 그룹 운임표","조합 / 기준 이력"]){
    await navPage.getByRole("button",{name:label,exact:true}).click();
    await samplePageStyle("운임 관리 / "+label);
    if(label==="동급 그룹 운임표"){
      const rateRow=await navPage.locator(".shipping-rates table.management-data-table tbody tr").first().evaluate(row=>{
        const cell=row.querySelector("td"),button=row.querySelector(".ui-button");
        return {height:Math.round(row.getBoundingClientRect().height),
          paddingTop:cell?parseFloat(getComputedStyle(cell).paddingTop):-1,
          paddingBottom:cell?parseFloat(getComputedStyle(cell).paddingBottom):-1,
          buttonHeight:button?Math.round(button.getBoundingClientRect().height):-1};
      });
      assert.ok(rateRow.paddingTop<=3.1 && rateRow.paddingBottom<=3.1,
        "Freight rate cells should use compact shared table spacing: "+JSON.stringify(rateRow));
      assert.ok(rateRow.height<=41,
        "Freight rate row is taller than other management table rows: "+JSON.stringify(rateRow));
      console.log("PASS: freight rate table compact computed row geometry",JSON.stringify(rateRow));
    }
  }
  await navMenu.getByRole("button",{name:"엑셀 관리"}).click();
  for(const label of ["공장 엑셀 대기","매장 발송 대기","엑셀 작성 이력"]){
    await navPage.getByRole("button",{name:label,exact:true}).click();
    await samplePageStyle("엑셀 관리 / "+label);
  }
  await navMenu.getByRole("button",{name:"거래처 관리"}).click();
  for(const label of ["거래처 목록","자동 메시지 편집"]){
    await navPage.getByRole("button",{name:label,exact:true}).click();
    await samplePageStyle("거래처 관리 / "+label);
  }
  const searches=layoutSamples.filter(x=>x.search).map(x=>x.search);
  for(const current of searches.slice(1)){
    for(const property of ["height","background","round","font","paddingLeft"])
      assert.equal(current[property],searches[0][property],
        "Management search "+property+" differs from freight reference: "+JSON.stringify(layoutSamples));
  }
  const titlePositions=layoutSamples.map(x=>x.heading.relativeLeft);
  assert.ok(Math.max(...titlePositions)-Math.min(...titlePositions)<=2,
    "Heading x origin inconsistent across pages: "+JSON.stringify(layoutSamples));
  // Full-HD layout contract: the shell and page are height-bounded and the
  // data table or tab panel owns scrolling. X overflow remains allowed for
  // the reserved Kakao pane and wide record columns.
  await navPage.setViewportSize({width:1920,height:1080});
  const measureFrame=async(label,innerSelector)=>{
    const m=await navPage.evaluate((innerSelector)=>{
      const sel=(s)=>document.querySelector(s);
      const outer=sel(".hub-shell-scroll"),root=sel(".hub-main-content > .management-container"),inner=sel(innerSelector);
      if(!outer||!root||!inner)return {missing:{outer:!!outer,root:!!root,inner:!!inner}};
      const rect=(e)=>e.getBoundingClientRect();
      const rootBox=rect(root),innerBox=rect(inner);
      return {outerHeight:outer.clientHeight,outerScrollHeight:outer.scrollHeight,
        rootHeight:root.clientHeight,rootScrollHeight:root.scrollHeight,
        rootBottom:Math.round(rootBox.bottom),innerBottom:Math.round(innerBox.bottom),
        innerScroll:inner.scrollHeight,innerHeight:inner.clientHeight,
        bodyScroll:document.scrollingElement?.scrollHeight??0,viewport:innerHeightForTest()};
      function innerHeightForTest(){return window.innerHeight}
    },innerSelector);
    assert.ok(!m.missing,"Required workspace missing in "+label+": "+JSON.stringify(m));
    assert.ok(m.outerScrollHeight<=m.outerHeight+2,
      label+" outer shell has unnecessary vertical scrollbar: "+JSON.stringify(m));
    assert.ok(m.rootScrollHeight<=m.rootHeight+2,
      label+" management page overflows viewport: "+JSON.stringify(m));
    assert.ok(m.innerBottom<=m.rootBottom+2,
      label+" internal workspace extends beyond page frame: "+JSON.stringify(m));
    assert.ok(m.bodyScroll<=m.viewport+2,
      label+" document itself scrolls vertically: "+JSON.stringify(m));
    return m;
  };
  const fullHD=[];
  const checkFullHD=async(menu,selector)=>{
    await navMenu.getByRole("button",{name:menu,exact:true}).click();
    fullHD.push({menu,...await measureFrame(menu,selector)});
  };
  await checkFullHD("상품 관리",".product-list-workspace .price-table-scroll");
  assert.ok((await navPage.evaluate(()=>window.__navNativeCatalogReads??0))>0,
    "Product list must request native management_products before measuring the visible table");
  const productNamePx=await navPage.locator(".product-prices .product-title-line b").first()
    .evaluate(el=>Number.parseFloat(getComputedStyle(el).fontSize));
  await checkFullHD("운임 관리",".shipping-product-list .shipping-table-scroll");
  const freightNamePx=await navPage.locator(".shipping-product-list .shipping-product-name > strong").first()
    .evaluate(el=>Number.parseFloat(getComputedStyle(el).fontSize));
  assert.equal(productNamePx,13,"Product manager list name must be 13px");
  assert.equal(freightNamePx,13,"Freight manager list name must be 13px");
  assert.equal(await navPage.locator(".shipping-explanation-footer").count(),0,
    "Unrelated bundle freight help footer must not occupy the list bottom");
  await navPage.getByRole("button",{name:"동급 배송 그룹 지정",exact:true}).click();
  fullHD.push({menu:"운임 관리 / 동급 배송 그룹 지정",...await measureFrame("배송 그룹 지정",".shipping-assignment-list .shipping-table-scroll")});
  await checkFullHD("거래처 관리",".management-scroll");
  const clientWidths=await navPage.locator(".client-table").evaluate(table=>{
    const heads=[...table.querySelectorAll("thead th")],cells=[...table.querySelectorAll("tbody tr:first-child td")];
    return {layout:getComputedStyle(table).tableLayout,headers:heads.map(x=>[Math.round(x.getBoundingClientRect().left),Math.round(x.getBoundingClientRect().width)]),
      data:cells.map(x=>[Math.round(x.getBoundingClientRect().left),Math.round(x.getBoundingClientRect().width)])};
  });
  assert.equal(clientWidths.layout,"fixed","Client table layout must be fixed");
  assert.deepEqual(clientWidths.headers,clientWidths.data,
    "Client header columns and data cells have different widths: "+JSON.stringify(clientWidths));
  await checkFullHD("설정",".settings-tab-panels");
  const settingsColumns=await navPage.locator(".settings-basic-top-grid").evaluate(grid=>{
    const sections=[...grid.children].map(el=>el.getBoundingClientRect());
    const sender=[...document.querySelectorAll(".settings-sender-grid > div")].map(el=>el.getBoundingClientRect());
    return {columns:sections.length,distinctXs:new Set(sections.map(r=>Math.round(r.left))).size,
      senderCount:sender.length,senderRowY:sender.map(r=>Math.round(r.top))};
  });
  assert.equal(settingsColumns.columns,2);
  assert.equal(settingsColumns.distinctXs,2,
    "Short basic settings fields should use two columns at 1080p");
  assert.equal(settingsColumns.senderCount,5);
  await checkFullHD("엑셀 관리",".excel-table-scroll");
  await checkFullHD("일일 결산",".daily-settlement");
  await checkFullHD("주문 내역",".order-history-list");
  console.log("FULL_HD_LAYOUT",JSON.stringify({fullHD,settingsColumns,clientWidths,productNamePx,freightNamePx}));
  await navPage.setViewportSize({width:1520,height:1000});
  console.log("PASS: 1080p navigation frames, scrolling ownership and client columns are consistent");

  console.log("PASS: 7 management titles and 5 shared search layouts are consistent");
  console.log("MANAGEMENT_STYLE_PROBE",JSON.stringify(styleProbe));
  // Shared tables must retain their native semantics and compress empty results
  // without leaving an oversized scroller behind. This uses the real React UI.
  const checkCompactEmpty = async (selector, label) => {
    const metrics = await navPage.locator(selector).evaluate((empty) => {
      const rect = empty.getBoundingClientRect();
      const style = getComputedStyle(empty);
      return {height:Math.round(rect.height),align:style.textAlign,
        font:parseFloat(style.fontSize),padding:parseFloat(style.paddingTop)};
    });
    assert.ok(metrics.height > 20 && metrics.height <= 80,
      label + " unexpectedly tall: " + JSON.stringify(metrics));
    assert.equal(metrics.align,"left",label + " must align list status left");
    assert.ok(metrics.font >= 12 && metrics.font <= 15,
      label + " uses an inconsistent type size: " + JSON.stringify(metrics));
  };

  await navMenu.getByRole("button",{name:"상품 관리"}).click();
  await navPage.getByRole("textbox",{name:"상품 검색"}).fill("__CI_EMPTY_PRODUCT__");
  assert.equal(await navPage.locator(".product-prices table.management-data-table").count(),1);
  await checkCompactEmpty(".product-prices .empty-state-compact","product");
  await navPage.getByRole("textbox",{name:"상품 검색"}).fill("");

  await navMenu.getByRole("button",{name:"거래처 관리"}).click();
  await navPage.getByRole("textbox",{name:"거래처 관리 검색"}).fill("__CI_EMPTY_CLIENT__");
  assert.equal(await navPage.locator(".client-table.management-data-table").count(),1);
  await checkCompactEmpty(".client-table + .empty-state-compact","client");
  await navPage.getByRole("textbox",{name:"거래처 관리 검색"}).fill("");

  await navMenu.getByRole("button",{name:"주문 내역"}).click();
  await navPage.getByRole("textbox",{name:"주문 검색"}).fill("__CI_EMPTY_ORDER__");
  assert.equal(await navPage.locator(".order-history-list table.management-data-table").count(),1);
  await checkCompactEmpty(".order-history-list > .empty-state-compact","order history");
  assert.ok((await navPage.evaluate(()=>window.__navNativeHistoryReads??0))>0,
    "Order history empty search must call the native Rust projection");
  await navPage.getByRole("textbox",{name:"주문 검색"}).fill("");

  await navMenu.getByRole("button",{name:"운임 관리"}).click();
  await navPage.getByRole("button",{name:"동급 배송 그룹 지정"}).click();
  await navPage.getByRole("textbox",{name:"배송 그룹 상품 검색"}).fill("__CI_EMPTY_FREIGHT__");
  const freightEmpty=navPage.locator(".shipping-table-scroll.shipping-list-empty");
  await freightEmpty.waitFor();
  assert.ok(await freightEmpty.evaluate(el=>el.getBoundingClientRect().height)<=130,
    "Empty freight table still reserves excessive vertical space");
  await checkCompactEmpty(".shipping-table-scroll .empty-state-compact","freight");
  await navPage.getByRole("textbox",{name:"배송 그룹 상품 검색"}).fill("");
  const freightRowSize=await navPage.locator(".shipping-assignment-list .shipping-table-scroll tbody tr").first().evaluate(row=>{
    const select=row.querySelector("select");
    return {height:row.getBoundingClientRect().height,
      selectHeight:select?.getBoundingClientRect().height??0};
  });
  assert.ok(freightRowSize.height <= 45 && freightRowSize.selectHeight <= 34,
    "Freight assignment table should match compact row controls: " + JSON.stringify(freightRowSize));

  await navPage.getByRole("button",{name:"상품별 기본 운임"}).click();
  await navPage.getByRole("textbox",{name:"상품별 운임 검색"}).fill("__CI_EMPTY_BASE_FREIGHT__");
  const baseFreightEmpty=navPage.locator(".shipping-product-list .shipping-table-scroll.shipping-list-empty");
  await baseFreightEmpty.waitFor();
  assert.ok(await baseFreightEmpty.evaluate(el=>el.getBoundingClientRect().height) <= 150,
    "Base freight empty table still reserves excessive vertical space");
  await checkCompactEmpty(".shipping-product-list .empty-state-compact","base freight");
  await navPage.getByRole("textbox",{name:"상품별 운임 검색"}).fill("");

  await navMenu.getByRole("button",{name:"엑셀 관리"}).click();
  await navPage.getByRole("button",{name:"엑셀 작성 이력"}).click();
  await navPage.getByRole("textbox",{name:"엑셀 목록 검색"}).fill("__CI_EMPTY_EXCEL__");
  const excelEmpty=navPage.locator(".excel-table-scroll.excel-list-empty");
  await excelEmpty.waitFor();
  assert.ok(await excelEmpty.evaluate(el=>el.getBoundingClientRect().height)<=320,
    "Excel table/response history reserves excessive space with zero results");
  assert.equal(await navPage.locator(".factory-reply-data-table").count(),0);
  await checkCompactEmpty(".excel-table-scroll > .empty-state-compact","Excel export");
  await checkCompactEmpty(".factory-reply-history .empty-state-compact","factory reply history");
  await navPage.setViewportSize({width:1120,height:800});
  await checkCompactEmpty(".excel-table-scroll > .empty-state-compact","Excel at narrow viewport");
  await navPage.setViewportSize({width:1520,height:1000});
  await navPage.getByRole("textbox",{name:"엑셀 목록 검색"}).fill("");
  console.log("PASS: native management tables and compact empty states across six screens");

  // Excel: a small caption must not take its own line while ample width remains.
  await navMenu.getByRole("button",{name:"엑셀 관리"}).click();
  await navPage.getByRole("button",{name:"매장 발송 대기"}).click();
  const excelRow=navPage.locator(".excel-table-scroll .excel-queue-table tbody tr").filter({hasText:"매장시험수취인"}).first();
  await excelRow.waitFor();
  assert.ok(await navPage.evaluate(() => window.__shipmentReadCalls.includes("read_shipments")),
    "Management navigation must use the native shipment projection");
  const excelLayout=await excelRow.evaluate((row)=>{
    const table=row.closest("table"),middle=row.querySelector("td:nth-child(3)");
    const caption=middle?.querySelector("small"),details=row.querySelector("details:not([open])");
    return {tableWidth:Math.round(table?.getBoundingClientRect().width??0),
      captionDisplay:caption?getComputedStyle(caption).display:null,
      captionMargin:caption?getComputedStyle(caption).marginTop:null,
      detailsDisplay:details?getComputedStyle(details).display:null,
      rowHeight:Math.round(row.getBoundingClientRect().height),
      cellTop:row.querySelector("td") ? parseFloat(getComputedStyle(row.querySelector("td")).paddingTop) : -1,
      cellBottom:row.querySelector("td") ? parseFloat(getComputedStyle(row.querySelector("td")).paddingBottom) : -1};
  });
  assert.equal(excelLayout.captionDisplay,"inline",JSON.stringify(excelLayout));
  assert.ok(excelLayout.rowHeight<=39,
    "Excel test row is unnecessarily tall at available width: "+JSON.stringify(excelLayout));
  assert.ok(excelLayout.cellTop<=3.1 && excelLayout.cellBottom<=3.1,
    "Excel table uses superseded 6px cell padding: "+JSON.stringify(excelLayout));
  console.log("PASS: Excel table uses compact rows and preserves inline information",JSON.stringify(excelLayout));
  await navMenu.getByRole("button",{name:"거래처 관리"}).click();
  // Client: Cancel keeps the draft, Discard keeps DB unchanged, Save persists it.
  await navPage.locator(".client-table tbody tr").filter({hasText:"검증악기"}).first().click();
  const clientModal = navPage.getByRole("dialog",{name:"거래처 상세 관리"});
  await auditModalLayout(clientModal,"거래처 상세 관리");
  await sampleCascade("거래처 상세 관리 모달");
  const clientAddress = clientModal.getByRole("textbox",{name:"거래처 주소"});
  const originalAddress = await clientAddress.inputValue();
  await clientAddress.fill("경기도 검증시 저장확인로 88");
  await clientModal.getByRole("button",{name:"닫기",exact:true}).click();
  await checkPrompt("client");
  assert.equal(await clientModal.evaluate((dialog) => dialog.open), true,
    "The edited client must stay open underneath the unsaved-changes dialog");
  await leave.getByRole("button",{name:"취소",exact:true}).click();
  assert.equal(await clientAddress.inputValue(),"경기도 검증시 저장확인로 88");
  await clientModal.getByRole("button",{name:"닫기",exact:true}).click();
  await leave.getByRole("button",{name:"저장 안 함"}).click();
  await clientModal.waitFor({state:"detached"});
  assert.equal((await mockState()).state.clients.find(c=>c.id==="ci-store-dealer").address,originalAddress);
  await navPage.locator(".client-table tbody tr").filter({hasText:"검증악기"}).first().click();
  await navPage.evaluate(() => { window.__injectPostSaveReadFailure = true; });
  await clientAddress.fill("경기도 검증시 저장확인로 89");
  await clientModal.getByRole("button",{name:"닫기",exact:true}).click();
  await leave.getByRole("button",{name:"저장",exact:true}).click();
  await clientModal.waitFor({state:"detached"});
  assert.equal((await mockState()).state.clients.find(c=>c.id==="ci-store-dealer").address,"경기도 검증시 저장확인로 89");
  assert.ok((await navPage.evaluate(()=>window.__navRustClientUpserts??0))>0,
    "Client save must use Rust upsert_client before the SQLite commit");
  // Background refresh may consume the injected read failure after save.
  // The committed address remains authoritative and visible either way.
  assert.equal(await navPage.evaluate(
    () => window.__nextLoadMustFail || window.__postSaveReadFaultObserved
  ), true);
  await navPage.evaluate(() => { window.__nextLoadMustFail = false; });
  await navPage.locator(".client-table tbody tr").filter({hasText:"검증악기"}).first().click();
  assert.equal(await clientAddress.inputValue(),"경기도 검증시 저장확인로 89");
  await clientModal.getByRole("button",{name:"닫기",exact:true}).click();
  await clientModal.waitFor({state:"detached"});
  console.log("PASS: committed client state displays without a post-save SQLite read");

  // Product: the existing product editor has the same three-choice leave guard.
  await navMenu.getByRole("button",{name:"상품 관리"}).click();
  // Mouse help opens only after 500ms, is excluded from Tab order,
  // and stays pinned until the next unrelated pointer or keyboard action.
  const productHelp = navPage.getByRole("button", { name: "상품 가격 수정 도움말" });
  const visibleHelp = navPage.locator(".help-tooltip-panel:popover-open");
  assert.equal(await productHelp.getAttribute("tabindex"), "-1");
  await productHelp.hover();
  await navPage.waitForTimeout(220);
  await navPage.mouse.move(4, 4);
  await navPage.waitForTimeout(370);
  assert.equal(await visibleHelp.count(), 0, "Hover below 500ms must not open help");
  await productHelp.hover();
  await navPage.waitForTimeout(260);
  assert.equal(await visibleHelp.count(), 0, "Help opened before 500ms");
  await visibleHelp.waitFor({state:"visible",timeout:2000});
  await productHelp.click();
  await navPage.mouse.move(4, 4);
  await navPage.waitForTimeout(240);
  assert.equal(await visibleHelp.count(), 1, "Clicked help must stay pinned on mouse leave");
  await navPage.keyboard.press("Tab");
  assert.equal(await visibleHelp.count(), 0, "Keyboard action must dismiss pinned help");
  assert.equal(await navPage.evaluate(() => document.activeElement?.classList.contains("help-tooltip-trigger")), false);
  await productHelp.click();
  assert.equal(await visibleHelp.count(), 1);
  await navPage.getByRole("textbox", { name: "상품 검색" }).click();
  assert.equal(await visibleHelp.count(), 0, "Clicking another control must dismiss pinned help");
  console.log("PASS: help tooltip mouse-only focus, delayed hover and click-to-pin");

  const productRows=navPage.locator(".product-prices tbody tr");
  await productRows.first().waitFor();
  const productDensity = await productRows.first().evaluate((row) => {
    const cell = row.querySelector("td");
    const price = row.querySelector("input[data-price-cell]");
    const button = row.querySelector("button");
    const cellStyle = cell ? getComputedStyle(cell) : null;
    return {
      row: row.getBoundingClientRect().height,
      cellTop: cellStyle ? parseFloat(cellStyle.paddingTop) : -1,
      cellBottom: cellStyle ? parseFloat(cellStyle.paddingBottom) : -1,
      price: price ? price.getBoundingClientRect().height : -1,
      priceWidth: price ? Math.round(price.getBoundingClientRect().width) : -1,
      priceParentWidth: price?.parentElement ? Math.round(price.parentElement.getBoundingClientRect().width) : -1,
      priceFont: price ? Number.parseFloat(getComputedStyle(price).fontSize) : -1,
      button: button ? button.getBoundingClientRect().height : -1,
    };
  });
  assert.ok(productDensity.row >= 30 && productDensity.row <= 38,
    "상품관리 상품 행이 지나치게 높음: " + JSON.stringify(productDensity));
  assert.ok(productDensity.cellTop <= 4 && productDensity.cellBottom <= 4,
    "상품관리 셀 상하 여백이 지나치게 큼: " + JSON.stringify(productDensity));
  assert.ok(productDensity.price <= 29 && productDensity.button <= 29,
    "상품관리 가격 입력창과 상세 버튼 높이가 불일치: " + JSON.stringify(productDensity));
  assert.ok(productDensity.priceWidth > 0 &&
    productDensity.priceWidth <= productDensity.priceParentWidth + 1,
    "가격 입력창의 구형 고정 폭이 셀을 넘어서 적용됨: " + JSON.stringify(productDensity));
  assert.ok(productDensity.priceFont >= 11 && productDensity.priceFont <= 14,
    "가격 입력창에 구형 큰 글씨가 적용됨: " + JSON.stringify(productDensity));
  console.log("PASS: product pricing rows and aligned action controls are compact");
  await productRows.first().getByRole("button",{name:"상세 관리"}).click();
  const productModal=navPage.getByRole("dialog",{name:"상품 상세 관리"});
  await auditModalLayout(productModal,"상품 상세 관리");
  await sampleCascade("상품 상세 관리 모달");
  const description=productModal.getByRole("textbox",{name:"상품설명"});
  const firstProductId=await navPage.evaluate(() => window.__navSaved().state.products[0].id);
  const beforeProduct=await mockState();
  await description.fill("상품설명 미저장 취소 검사");
  await productModal.getByRole("button",{name:"닫기",exact:true}).click();
  await checkPrompt("product");
  await leave.getByRole("button",{name:"취소",exact:true}).click();
  assert.equal(await description.inputValue(),"상품설명 미저장 취소 검사");
  await productModal.getByRole("button",{name:"닫기",exact:true}).click();
  await leave.getByRole("button",{name:"저장 안 함"}).click();
  await productModal.waitFor({state:"detached"});
  assert.equal((await mockState()).saves.length,beforeProduct.saves.length);
  await productRows.first().getByRole("button",{name:"상세 관리"}).click();
  await description.fill("상품설명 저장 완료 검사");
  await productModal.getByRole("button",{name:"닫기",exact:true}).click();
  await leave.getByRole("button",{name:"저장",exact:true}).click();
  await productModal.waitFor({state:"detached"});
  const productAfter=await mockState();
  assert.equal(productAfter.saves.length,beforeProduct.saves.length+1);
  assert.ok(productAfter.state.products.some(p=>p.subtitle==="상품설명 저장 완료 검사"));
  assert.ok((await navPage.evaluate(()=>window.__navRustProductUpserts??0))>0,
    "Product details must use Rust upsert_product_from_editor");
  console.log("PASS: product detail Save / Discard / Cancel (actual React modal)");

  // The freight list should have the same dense vertical rhythm as product pricing.
  await navMenu.getByRole("button",{name:"운임 관리"}).click();
  const freightRows = navPage.locator(".shipping-product-list .shipping-table-scroll tbody tr");
  await freightRows.first().waitFor();
  const freightDensity = await freightRows.first().evaluate((row) => {
    const cell = row.querySelector("td");
    const button = row.querySelector("button");
    const cellStyle = cell ? getComputedStyle(cell) : null;
    return {
      row: row.getBoundingClientRect().height,
      cellTop: cellStyle ? parseFloat(cellStyle.paddingTop) : -1,
      cellBottom: cellStyle ? parseFloat(cellStyle.paddingBottom) : -1,
      button: button ? button.getBoundingClientRect().height : -1,
    };
  });
  assert.ok(freightDensity.row >= 30 && freightDensity.row <= 38,
    "운임관리 상품 행이 지나치게 높음: " + JSON.stringify(freightDensity));
  assert.ok(freightDensity.cellTop <= 4 && freightDensity.cellBottom <= 4,
    "운임관리 셀 상하 여백이 지나치게 큼: " + JSON.stringify(freightDensity));
  assert.ok(freightDensity.button <= 29,
    "운임관리 기본 운임 버튼이 지나치게 높음: " + JSON.stringify(freightDensity));
  console.log("PASS: freight product rows match compact vertical rhythm");

  // Closing a freight editor must prompt while the original dialog is still open.
  assert.ok((await navPage.evaluate(()=>window.__navRustProductFreightReads??0))>0,
    "Freight product editor must wait for the native product_freight_view result");
  await navPage.getByRole("button",{name:"기본 운임 설정"}).first().click();
  const freightEditor = navPage.getByRole("dialog",{name:/운임 설정/});
  await auditModalLayout(freightEditor,"상품별 운임 설정");
  await freightEditor.getByLabel("최대 묶음 수량").selectOption("2");
  await freightEditor.getByRole("button",{name:"닫기 ×"}).click();
  await checkPrompt("freight modal close");
  assert.equal(await freightEditor.evaluate((dialog) => dialog.open),true);
  await leave.getByRole("button",{name:"취소",exact:true}).click();
  assert.equal(await freightEditor.evaluate((dialog) => dialog.open),true);
  await freightEditor.getByRole("button",{name:"닫기 ×"}).click();
  await leave.getByRole("button",{name:"저장 안 함"}).click();
  await freightEditor.waitFor({state:"detached"});
  console.log("PASS: freight editor stays open until Save / Discard / Cancel decision");

  // Shipping: pending group assignment stays on Cancel, vanishes on Discard,
  // and is recorded only on Save.
  await navMenu.getByRole("button",{name:"운임 관리"}).click();
  const assignTab=navPage.getByRole("button",{name:"동급 배송 그룹 지정"});
  const historyTab=navPage.getByRole("button",{name:"조합 / 기준 이력"});
  await assignTab.click();
  const groupSelector=navPage.locator(".shipping-table-scroll tbody select").first();
  await groupSelector.selectOption("ci-ui-shipgroup");
  await historyTab.click();
  await checkPrompt("shipping");
  await leave.getByRole("button",{name:"취소",exact:true}).click();
  assert.equal(await groupSelector.inputValue(),"ci-ui-shipgroup");
  await historyTab.click();
  await leave.getByRole("button",{name:"저장 안 함"}).click();
  assert.equal((await mockState()).state.products.some(p=>p.shippingGroupId==="ci-ui-shipgroup"),false);
  await assignTab.click();
  await groupSelector.selectOption("ci-ui-shipgroup");
  await historyTab.click();
  await leave.getByRole("button",{name:"저장",exact:true}).click();
  await navPage.getByRole("button",{name:"조합 / 기준 이력","exact":true}).waitFor();
  await navPage.waitForFunction(() => window.__navSaved().state.products.some(
    product => product.shippingGroupId === "ci-ui-shipgroup"
  ));
  console.log("PASS: shipping group Save / Discard / Cancel (actual React tabs)");

  // Reception navigation autosaves the independent working copy without
  // presenting a decision dialog or creating a confirmed order.
  await navPage.reload();
  await navPage.getByRole("button",{name:"캡처 범위 지정"}).click();
  const ocr=navPage.getByRole("dialog",{name:"OCR 문자 인식 검토"});
  try {
    await ocr.getByRole("button",{name:"원문 교체"}).click({timeout:5000});
  } catch (error) {
    const diag=await navPage.evaluate(()=>({
      notices:[...document.querySelectorAll(".source-inline-status,.app-notice,[role=alert]")].map(el=>el.textContent?.trim()?.slice(0,260)),
      dialogs:[...document.querySelectorAll("dialog")].map(el=>({label:el.getAttribute("aria-label"),text:el.textContent?.slice(0,350)})),
      ocrPhase:document.querySelector(".source-ocr-progress")?.textContent,
      captureButton:[...document.querySelectorAll("button")].find(x=>x.textContent?.includes("캡처 범위 지정"))?.outerHTML?.slice(0,400),
      navOcrCalls:window.__navOcrCalls||[],
    }));
    console.error("NAV_OCR_PRECONDITION_DIAGNOSTICS",JSON.stringify(diag));
    throw error;
  }
  await navPage.waitForFunction(() => document.querySelector(".source-document")?.textContent?.includes("검증 발주 원문"));
  assert.equal(await navPage.evaluate(() => window.__navNativeOcrReplacements),1,
    "OCR review must use the native replace_reception action, not a TS-only update");
  const receiptBefore=await mockState();
  const raw="검증 발주 원문 709B 2개";
  await navMenu.getByRole("button",{name:"상품 관리"}).click();
  await navPage.getByRole("heading",{name:/상품 가격표/}).waitFor();
  assert.equal(await leave.count(),0,"Reception navigation must not ask to save or discard");
  const receiptAfter=await mockState();
  const savedWorking=receiptAfter.working.find(o=>o.raw===raw);
  assert.ok(savedWorking && !savedWorking.confirmedAt,"Navigation must flush unconfirmed working copy");
  assert.deepEqual(receiptAfter.state.orders,receiptBefore.state.orders,"Working copy must stay out of confirmed order history");
  assert.equal(receiptAfter.state.revision,receiptBefore.state.revision,"Working copy must not advance business revision");
  assert.equal(receiptAfter.saves.length,receiptBefore.saves.length,"Working copy must not use state_save");
  assert.ok(await navPage.evaluate(()=>window.__navWorkingReads>0 && window.__navWorkingWrites>0));
  await navMenu.getByRole("button",{name:"접수",exact:true}).click();
  await navPage.waitForFunction(text=>document.querySelector(".source-document")?.textContent?.includes(text),raw);
  // Preserve only this scenario across reload; other fixtures start clean.
  await navPage.evaluate(()=>{
    sessionStorage.setItem("ci-working-restart","1");
    sessionStorage.setItem("ci-working-receptions",JSON.stringify(window.__navSaved().working));
  });
  await navPage.reload();
  await navPage.waitForFunction(id=>window.__navWorkingReads>0 &&
    window.__navSaved().working.some(o=>o.id===id),savedWorking.id);
  await navPage.waitForFunction(text=>document.querySelector(".source-document")?.textContent?.includes(text),raw);
  assert.equal((await mockState()).state.orders.length,navFixture.orders.length);
  await navPage.evaluate(()=>{
    sessionStorage.removeItem("ci-working-restart");
    sessionStorage.removeItem("ci-working-receptions");
  });
  console.log("PASS: reception working-copy autosave, navigation and reload preserve unconfirmed order");

  // Automatic-message sub-tabs are independent editors. Switching without
  // saving must not silently discard text (the previous unmount bug).
  await navPage.reload();
  await navMenu.getByRole("button",{name:"거래처 관리"}).click();
  const clientSubnav=navPage.getByRole("navigation",{name:"거래처 관리 메뉴"});
  await clientSubnav.getByRole("button",{name:"자동 메시지 편집"}).click();
  const messageSubnav=navPage.getByRole("navigation",{name:"자동 메시지 편집 종류"});
  const commonTab=messageSubnav.getByRole("button",{name:"상황별 공통 안내"});
  const productNoticeTab=messageSubnav.getByRole("button",{name:"잠정 상품 선택 안내"});
  const automaticText=navPage.getByRole("textbox",{name:"선택한 자동 메시지 편집"});
  const originalTemplate=await automaticText.inputValue();
  await automaticText.fill(originalTemplate+"\n검증 전용 문장");
  await productNoticeTab.click();
  await checkPrompt("automatic-message internal tab");
  await leave.getByRole("button",{name:"취소",exact:true}).click();
  assert.equal(await automaticText.inputValue(),originalTemplate+"\n검증 전용 문장");
  await productNoticeTab.click();
  await leave.getByRole("button",{name:"저장 안 함"}).click();
  await navPage.getByRole("heading",{name:/상품별 안내문 등록/}).waitFor();
  assert.equal((await mockState()).state.settings.automaticMessageTemplates?.colorDefault?.includes("검증 전용 문장")??false,false);
  await commonTab.click();
  await automaticText.fill(originalTemplate+"\n저장 검증 문장");
  await productNoticeTab.click();
  await leave.getByRole("button",{name:"저장",exact:true}).click();
  await navPage.getByRole("heading",{name:/상품별 안내문 등록/}).waitFor();
  assert.equal((await mockState()).state.settings.automaticMessageTemplates?.colorDefault?.includes("저장 검증 문장"),true);
  console.log("PASS: automatic-message subtab Save / Discard / Cancel");

  // Product-specific notice: navigation uses the same safe three choices.
  const productSearch=navPage.getByRole("textbox",{name:"안내문을 등록할 상품 검색"});
  // The first keystroke must survive the tab transition without waiting or retrying.
  await productSearch.fill("BD");
  await navPage.waitForTimeout(350);
  assert.equal(await productSearch.inputValue(),"BD",
    "The first product-notice search input must not reset after the editor mounts");
  const firstProductNotice=navPage.locator('[aria-label="잠정 상품 선택 안내"] button.family-list-row').first();
  await firstProductNotice.waitFor();
  await firstProductNotice.click();
  const noticeText=navPage.getByRole("textbox",{name:"상품별 잠정 선택 안내문"});
  await noticeText.fill("검증용 안내문 - 저장하지 마세요");
  await commonTab.click();
  await checkPrompt("product-specific notice subtab");
  await leave.getByRole("button",{name:"취소",exact:true}).click();
  assert.equal(await noticeText.inputValue(),"검증용 안내문 - 저장하지 마세요");
  await commonTab.click();
  await leave.getByRole("button",{name:"저장 안 함"}).click();
  await automaticText.waitFor();
  assert.equal(Object.keys((await mockState()).state.settings.provisionalProductNotices??{}).length,0);
  await productNoticeTab.click();
  // Returning to this tab does not discard the previously entered search.
  assert.equal(await productSearch.inputValue(),"BD");
  await firstProductNotice.click();
  await noticeText.fill("검증용 안내문 - 저장합니다");
  await commonTab.click();
  await leave.getByRole("button",{name:"저장",exact:true}).click();
  await automaticText.waitFor();
  assert.ok(Object.values((await mockState()).state.settings.provisionalProductNotices??{})
    .some(value=>value==="검증용 안내문 - 저장합니다"));
  console.log("PASS: product-specific notice subtab Save / Discard / Cancel");
  // In-place edits must ask before switching records, even when the page does not change.
  await navMenu.getByRole("button", {name:"상품 관리"}).click();
  const productSubnav = navPage.getByRole("navigation", {name:"상품 관리 메뉴"});
  await productSubnav.getByRole("button", {name:"브랜드 관리"}).click();
  const brandInput = navPage.getByRole("textbox", {name:"브랜드 공식명"});
  const readVisibleInput = (label) => navPage.evaluate((name)=>{
    const field=document.querySelector('input[aria-label="'+name+'"]');
    if(!field || !field.getClientRects().length) throw Error("Editor is not visibly mounted: "+name);
    return field.value;
  },label);
  const brandLayout = await navPage.locator(".registry-brand-manager").evaluate((root) => {
    const fields = [...root.querySelectorAll(".registry-edit-form > .field")];
    const firstRow = root.querySelector(".registry-list .registry-row");
    const action = firstRow?.querySelector("button");
    return {
      fieldCount: fields.length,
      fieldMargins: fields.map((field) => parseFloat(getComputedStyle(field).marginBottom)),
      labelSizes: fields.map((field) => parseFloat(getComputedStyle(field.querySelector("label")).fontSize)),
      rowHeight: firstRow?.getBoundingClientRect().height ?? 0,
      buttonHeight: action?.getBoundingClientRect().height ?? 0,
    };
  });
  assert.equal(brandLayout.fieldCount, 4, JSON.stringify(brandLayout));
  assert.ok(brandLayout.fieldMargins.every((margin) => margin === 0), JSON.stringify(brandLayout));
  assert.ok(brandLayout.labelSizes.every((size) => size === 14),
    "Brand fields must use common label size: " + JSON.stringify(brandLayout));
  assert.ok(brandLayout.rowHeight <= 60 && brandLayout.buttonHeight <= 34,
    "Brand rows must stay compact: " + JSON.stringify(brandLayout));
  const brandRow = (name) => navPage.getByRole("list", {name:"등록된 브랜드"})
    .getByRole("listitem").filter({hasText:name});
  const editBrand = (name) => brandRow(name).getByRole("button", {name:"정정"}).click();
  await editBrand("CI검증브랜드A");
  await brandInput.fill("CI브랜드수정취소시험");
  await editBrand("CI검증브랜드B");
  await checkPrompt("brand switch");
  await leave.getByRole("button", {name:"취소",exact:true}).click();
  assert.equal(await readVisibleInput("브랜드 공식명"),"CI브랜드수정취소시험");
  await editBrand("CI검증브랜드B");
  await leave.getByRole("button", {name:"저장 안 함"}).click();
  assert.equal(await readVisibleInput("브랜드 공식명"),"CI검증브랜드B");
  await editBrand("CI검증브랜드A");
  await brandInput.fill("CI검증브랜드A-저장");
  await editBrand("CI검증브랜드B");
  await leave.getByRole("button", {name:"저장",exact:true}).click();
  assert.equal(await readVisibleInput("브랜드 공식명"),"CI검증브랜드B");
  assert.equal((await mockState()).state.brands.find(b => b.id==="ci-brand-a").name,"CI검증브랜드A-저장");
  assert.deepEqual((await mockState()).state.brands.find(b => b.id==="ci-brand-a").aliases,[]);
  assert.ok((await navPage.evaluate(()=>window.__navRustBrandUpserts??0))>0,
    "Brand save must invoke native upsert_brand");
  console.log("PASS: brand target switch Save / Discard / Cancel");

  await productSubnav.getByRole("button", {name:"별칭 관리"}).click();
  const aliasInput = navPage.getByRole("textbox", {name:"관리 별칭"});
  const aliasLayout = await navPage.locator(".alias-manager").evaluate((root) => {
    const fields = [...root.querySelectorAll(".registry-edit-form > .field")];
    const action = root.querySelector(".registry-list .registry-row > button");
    return {
      fieldCount: fields.length,
      fieldMargins: fields.map((field) => parseFloat(getComputedStyle(field).marginBottom)),
      buttonHeight: action?.getBoundingClientRect().height ?? 0,
    };
  });
  assert.equal(aliasLayout.fieldCount, 2, JSON.stringify(aliasLayout));
  assert.ok(aliasLayout.fieldMargins.every((margin) => margin === 0), JSON.stringify(aliasLayout));
  assert.ok(aliasLayout.buttonHeight <= 34, JSON.stringify(aliasLayout));
  const editAlias = (name) => navPage.getByRole("list", {name:"등록된 별칭"})
    .getByRole("listitem").filter({hasText:name})
    .getByRole("button", {name:"연결 정정"}).click();
  await editAlias("CI회귀별칭A");
  await aliasInput.fill("CI별칭수정취소시험");
  await editAlias("CI회귀별칭B");
  await checkPrompt("alias switch");
  await leave.getByRole("button", {name:"취소",exact:true}).click();
  assert.equal(await readVisibleInput("관리 별칭"),"CI별칭수정취소시험");
  await editAlias("CI회귀별칭B");
  await leave.getByRole("button", {name:"저장 안 함"}).click();
  assert.equal(await readVisibleInput("관리 별칭"),"CI회귀별칭B");
  await editAlias("CI회귀별칭A");
  await aliasInput.fill("CI회귀별칭A저장검사");
  await editAlias("CI회귀별칭B");
  await leave.getByRole("button", {name:"저장",exact:true}).click();
  assert.equal(await readVisibleInput("관리 별칭"),"CI회귀별칭B");
  assert.equal((await mockState()).state.aliases.find(a => a.id==="ci-alias-a").text,"CI회귀별칭A저장검사");
  console.log("PASS: alias target switch Save / Discard / Cancel");

  await productSubnav.getByRole("button", {name:"모델군 관리"}).click();
  const colorName = navPage.locator("#new-color-group");
  const colorForm = await navPage.locator(".family-create-form").evaluate((form) => {
    const field = form.querySelector(".field");
    const label = field?.querySelector("label");
    const input = field?.querySelector("input");
    const button = form.querySelector("button");
    return {
      labelFor: label?.htmlFor,
      inputId: input?.id,
      marginBottom: field ? getComputedStyle(field).marginBottom : "",
      inputRight: input?.getBoundingClientRect().right ?? 0,
      buttonLeft: button?.getBoundingClientRect().left ?? 0,
      buttonHeight: button?.getBoundingClientRect().height ?? 0,
      gap: getComputedStyle(form).columnGap,
    };
  });
  assert.equal(colorForm.labelFor, colorForm.inputId, JSON.stringify(colorForm));
  assert.equal(colorForm.marginBottom, "0px", JSON.stringify(colorForm));
  assert.ok(colorForm.buttonHeight >= 32 && colorForm.buttonHeight <= 44, JSON.stringify(colorForm));
  assert.ok(colorForm.buttonLeft >= colorForm.inputRight, JSON.stringify(colorForm));
  await colorName.fill("CI 미등록 모델군");
  await navMenu.getByRole("button", {name:"거래처 관리"}).click();
  await checkPrompt("unregistered color group name");
  await leave.getByRole("button", {name:"취소",exact:true}).click();
  assert.equal(await colorName.inputValue(),"CI 미등록 모델군");
  await navMenu.getByRole("button", {name:"거래처 관리"}).click();
  await leave.getByRole("button", {name:"저장",exact:true}).click();
  assert.equal(await colorName.inputValue(),"CI 미등록 모델군");
  await navMenu.getByRole("button", {name:"거래처 관리"}).click();
  await leave.getByRole("button", {name:"저장 안 함"}).click();
  assert.equal((await mockState()).state.settings.colorGuidanceGroups?.length ?? 0,0);
  console.log("PASS: unregistered model-group name cannot vanish or auto-create");

  // A real model-group save must survive the following Close action. Group
  // ordering also follows name -> add products -> registered products.
  await navMenu.getByRole("button", {name:"상품 관리",exact:true}).click();
  await productSubnav.getByRole("button", {name:"모델군 관리",exact:true}).click();
  const modelGroupTitle="CI 709 모델군 저장 확인";
  await navPage.locator("#new-color-group").fill(modelGroupTitle);
  await navPage.getByRole("button",{name:"그룹 생성",exact:true}).click();
  const editorSection=navPage.locator(".family-editor-scroll");
  const editorOrder=await editorSection.evaluate(root=>{
    const name=root.querySelector("#color-group-name");
    const blocks=[...root.querySelectorAll(".family-members-section")];
    const add=blocks.find(block=>block.querySelector("h3")?.textContent?.trim()==="상품 추가");
    const members=blocks.find(block=>block.querySelector("h3")?.textContent?.trim()==="등록한 상품");
    return {
      name:name?.getBoundingClientRect().top ?? -1,
      add:add?.getBoundingClientRect().top ?? -1,
      members:members?.getBoundingClientRect().top ?? -1,
      dropdown:root.querySelector("#representative-product") !== null,
    };
  });
  assert.ok(editorOrder.name>=0&&editorOrder.add>editorOrder.name&&
    editorOrder.members>editorOrder.add&&!editorOrder.dropdown,
    "Model-group editor order must be name / add / members: "+JSON.stringify(editorOrder));
  const memberSearch=navPage.getByRole("textbox",{name:"모델군 상품 검색"});
  for(const exactName of ["BD 709 / 블랙 / 타공 상판","BD 709-1 / 블랙 / 비타공 상판"]){
    await memberSearch.fill(exactName);
    const match=navPage.locator(".family-search-results .family-member").filter({hasText:exactName});
    await match.getByRole("button",{name:"추가",exact:true}).click();
  }
  const repRow=navPage.locator(".family-member-table .family-member")
    .filter({hasText:"BD 709 / 블랙 / 타공 상판"});
  await repRow.getByRole("button",{name:"대표 지정",exact:true}).click();
  assert.equal(await repRow.locator(".family-representative-tag").innerText(),"대표모델");
  assert.equal(await navPage.locator(".family-member-table .family-member").count(),2);
  const editorFooter=navPage.locator(".family-editor-footer");
  assert.equal(await editorFooter.getByRole("button",{name:"변경 취소",exact:true}).count(),0);
  await editorFooter.getByRole("button",{name:"변경사항 저장",exact:true}).click();
  await navPage.waitForFunction(name=>Object.values(
    window.__navSaved().state.settings.colorGuidanceGroups ?? {},
  ).some(group=>group.name===name&&group.productIds?.length===2&&group.representativeProductId),
  modelGroupTitle);
  assert.equal(await editorFooter.getByRole("button",{name:"변경 취소",exact:true}).count(),0);
  assert.equal(await editorFooter.getByRole("button",{name:"변경사항 저장",exact:true}).count(),0);
  await editorFooter.getByRole("button",{name:"닫기",exact:true}).click();
  const savedGroup=()=>navPage.locator(".family-list-row").filter({hasText:modelGroupTitle});
  await savedGroup().click();
  assert.equal(await navPage.locator(".family-member-table .family-member").count(),2,
    "Closing a saved model-group editor must not roll back registered products");
  assert.equal(await navPage.locator(".family-member-table .family-representative-tag").count(),1);
  // Unsaved changes must prompt, and discarding them must use the last
  // committed baseline rather than resetting freshly saved data.
  await navPage.locator("#color-group-name").fill("CI 709 모델군 임시 수정");
  await editorFooter.getByRole("button",{name:"닫기",exact:true}).click();
  await checkPrompt("model group close with unsaved changes");
  await leave.getByRole("button",{name:"저장 안 함",exact:true}).click();
  await savedGroup().click();
  assert.equal(await navPage.locator("#color-group-name").inputValue(),modelGroupTitle);
  assert.equal(await navPage.locator(".family-member-table .family-representative-tag").count(),1);
  console.log("PASS: MODEL_GROUP_EDITOR_ORDER_REPRESENTATIVE_SAVE_CLOSE_PERSISTENCE");

  await navMenu.getByRole("button", {name:"운임 관리"}).click();
  await navPage.getByRole("button", {name:"동급 그룹 운임표"}).click();
  const shippingName = navPage.getByRole("textbox", {name:"새 배송 그룹명"});
  const shippingForm = await navPage.locator(".shipping-rates .new-group").evaluate((form) => {
    const field = form.querySelector(".field");
    const label = field?.querySelector("label");
    const input = field?.querySelector("input");
    const button = form.querySelector("button");
    const actions = form.closest(".shipping-rates")?.querySelector(".shipping-group-actions");
    const action = actions?.querySelector("button");
    return {
      labelFor: label?.htmlFor,
      inputId: input?.id,
      marginBottom: field ? getComputedStyle(field).marginBottom : "",
      labelSize: label ? parseFloat(getComputedStyle(label).fontSize) : 0,
      inputBottom: input?.getBoundingClientRect().bottom ?? 0,
      buttonBottom: button?.getBoundingClientRect().bottom ?? 0,
      actionHeight: action?.getBoundingClientRect().height ?? null,
      actionGap: actions ? getComputedStyle(actions).columnGap : null,
    };
  });
  assert.equal(shippingForm.labelFor, shippingForm.inputId, JSON.stringify(shippingForm));
  assert.equal(shippingForm.marginBottom, "0px", JSON.stringify(shippingForm));
  assert.equal(shippingForm.labelSize, 14, "Shipping form label differs from registry fields");
  assert.ok(Math.abs(shippingForm.inputBottom - shippingForm.buttonBottom) <= 2,
    JSON.stringify(shippingForm));
  if (shippingForm.actionHeight !== null)
    assert.ok(shippingForm.actionHeight <= 34, JSON.stringify(shippingForm));
  await shippingName.fill("CI 미등록 운임 그룹");
  await navMenu.getByRole("button", {name:"상품 관리"}).click();
  await checkPrompt("unregistered shipping group name");
  await leave.getByRole("button", {name:"취소",exact:true}).click();
  assert.equal(await shippingName.inputValue(),"CI 미등록 운임 그룹");
  await navMenu.getByRole("button", {name:"상품 관리"}).click();
  await leave.getByRole("button", {name:"저장",exact:true}).click();
  assert.equal(await shippingName.inputValue(),"CI 미등록 운임 그룹");
  await navMenu.getByRole("button", {name:"상품 관리"}).click();
  await leave.getByRole("button", {name:"저장 안 함"}).click();
  assert.equal((await mockState()).state.shipping.groups.some(g => g.name==="CI 미등록 운임 그룹"),false);
  console.log("PASS: unregistered shipping-group name cannot vanish or auto-create");

  await navMenu.getByRole("button", {name:"엑셀 관리"}).click();
  await navPage.getByRole("button", {name:"매장 발송 대기"}).click();
  const freightRow=navPage.locator('[data-queue-id="ci-store-queue"]');
  await freightRow.getByText("관리", {exact:true}).click();
  const freightAmount=freightRow.locator(".actual-freight-field input.money-input");
  await freightAmount.fill("5300");
  const excelSearch=navPage.getByRole("textbox", {name:"엑셀 목록 검색"});
  await excelSearch.fill("일치하지 않는 검증어");
  await freightRow.waitFor({state:"detached"});
  await excelSearch.fill("");
  await freightRow.getByText("관리", {exact:true}).click();
  assert.equal((await freightAmount.inputValue()).replaceAll(",",""),"5300");
  await navMenu.getByRole("button", {name:"상품 관리"}).click();
  await checkPrompt("freight draft after filtering");
  await leave.getByRole("button", {name:"취소",exact:true}).click();
  assert.equal((await freightAmount.inputValue()).replaceAll(",",""),"5300");
  await navMenu.getByRole("button", {name:"상품 관리"}).click();
  await leave.getByRole("button", {name:"저장 안 함"}).click();
  assert.equal((await mockState()).state.workflow.shipments.find(s=>s.id==="ci-store-ship").actualFreight?.STORE,undefined);
  await navMenu.getByRole("button", {name:"엑셀 관리"}).click();
  await navPage.getByRole("button", {name:"매장 발송 대기"}).click();
  await freightRow.getByText("관리", {exact:true}).click();
  await freightAmount.fill("4100");
  await navPage.getByRole("button", {name:"엑셀 작성 이력"}).click();
  await checkPrompt("freight save on internal tab");
  await leave.getByRole("button", {name:"저장",exact:true}).click();
  await navPage.waitForFunction(() => window.__navSaved().state.workflow.shipments
    .find(s=>s.id==="ci-store-ship").actualFreight?.STORE===4100);
  assert.ok((await navPage.evaluate(()=>window.__navRustFreightWrites??0))>0,
    "Actual freight Save must invoke Rust record_actual_freight");
  console.log("PASS: actual freight survives filtering and supports Save / Discard / Cancel");

  const cascadeInventory=cascadeSources.map(candidate=>{
    const observed=cascadeSeen.get(candidate.key);
    return {key:candidate.key,selector:candidate.selector,property:candidate.property,
      context:candidate.context,files:candidate.files,values:candidate.values,
      category:observed?.count>0 ? "MATCHED_IN_RENDERED_VIEW" :
        observed?.unsupportedSelector ? "UNSUPPORTED_SELECTOR" :
        candidate.context!=="base" ? "CONDITIONAL_NOT_OBSERVED" : "NOT_OBSERVED_IN_SAMPLED_VIEWS",
      count:observed?.count??0,
      actual:[...(observed?.actual??[])].slice(0,3),
      screens:[...(observed?.screens??[])].slice(0,5)};
  });
  assert.equal(cascadeInventory.length,cascadeSources.length);
  console.log("CSS_CASCADE_CLASSIFICATION",JSON.stringify(cascadeInventory));
  console.log("CSS_CASCADE_COUNTS",JSON.stringify({
    candidates:cascadeInventory.length,observed:cascadeInventory.filter(x=>x.category==="MATCHED_IN_RENDERED_VIEW").length,
    unobserved:cascadeInventory.filter(x=>x.category==="NOT_OBSERVED_IN_SAMPLED_VIEWS").length,
    conditionalNotObserved:cascadeInventory.filter(x=>x.category==="CONDITIONAL_NOT_OBSERVED").length,
    unsupportedSelectors:cascadeInventory.filter(x=>x.category==="UNSUPPORTED_SELECTOR").length,
    screens:styleProbe.length,
    observedStates:[...new Set([...cascadeSeen.values()].flatMap(e=>[...e.screens]))].length}));
  assert.ok(cascadeInventory.length>=100,"Cross-file CSS collision inventory unexpectedly incomplete");



  // Stage 7: mount the current production components in a browser-only fixture.
  // The removed WorkingRawDialog is covered by its native correction tests;
  // the current CorrectionPanel replaces its retired visual sample.
  // Do not submit business saves. Test every listed popup mode, including long
  // content, errors, busy state, and the unique manual-classification surface.
  await navPage.evaluate(()=>{
    const original=window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke=(command,args)=>{
      if(command==="receipt_archive"){
        window.__navModalArchiveReads=(window.__navModalArchiveReads??0)+1;
        return Promise.resolve([{id:"receipt:ci-modal-audit",orderId:"ci-modal-audit",
          record:{original:"CI 접수 원문 보존 검증",at:"2026-11-07T09:00:00Z",actor:"검증 직원"}}]);
      }
      return original(command,args);
    };
  });
  const mountModalFixture=async()=>{
    await navMenu.getByRole("button",{name:"설정",exact:true}).click();
    await navPage.getByRole("tab",{name:"시스템",exact:true}).click();
    await navPage.locator("#settings-panel-system").waitFor();
    await navPage.evaluate(async()=>{
      const fixture=await import("/tests/browser/modal-workbench.tsx");
      fixture.mountModalFixture(await window.bando.load());
    });
    await navPage.locator("#dev-popup").waitFor();
  };
  const unmountModalFixture=async()=>{
    await navPage.evaluate(async()=>{
      const fixture=await import("/tests/browser/modal-workbench.tsx");
      fixture.unmountModalFixture();
    });
    await navPage.locator("#ci-modal-fixture").waitFor({state:"detached"});
  };
  await mountModalFixture();
  const popupSelect=navPage.locator("#dev-popup");
  await popupSelect.waitFor();
  const popupOpen=navPage.getByRole("button",{name:"선택한 실제 화면 열기"});
  const stage7Records=[];
  const measureStage7=async(label,dialog)=>{
    const result=await dialog.evaluate(element=>{
      const rect=element.getBoundingClientRect();
      const panel=element.querySelector(":scope > .modal");
      const heading=panel?.querySelector(":scope > header h2");
      const close=panel?.querySelector(":scope > header button");
      const fields=panel?.querySelector(".modal-fields");
      const scrollOwner=panel?.querySelector(".client-editor-body, .product-detail-body")
        ??fields??panel;
      const b=scrollOwner.getBoundingClientRect();
      return {label:element.getAttribute("aria-label"),
        width:Math.round(rect.width),height:Math.round(rect.height),
        top:Math.round(rect.top),bottom:Math.round(rect.bottom),
        left:Math.round(rect.left),right:Math.round(rect.right),
        titleFont:heading?parseFloat(getComputedStyle(heading).fontSize):0,
        closeHeight:close?Math.round(close.getBoundingClientRect().height):0,
        scrollOwner:scrollOwner.className?.toString()??"",
        scrollStyle:getComputedStyle(scrollOwner).overflowY,
        scrollHeight:scrollOwner.scrollHeight,clientHeight:scrollOwner.clientHeight,
        scrollBoxBottom:Math.round(b.bottom),
        viewportWidth:window.innerWidth,viewportHeight:window.innerHeight,
        focused:element.contains(document.activeElement),
        panelOverflow:panel?getComputedStyle(panel).overflowY:"",
        controlAudit:[...panel.querySelectorAll("input:not([type=hidden]):not([type=file]), textarea, select, button")]
          .filter(node=>getComputedStyle(node).display!=="none" && node.getBoundingClientRect().width>0)
          .map(node=>{
            const box=node.getBoundingClientRect();
            return {tag:node.tagName.toLowerCase(),label:node.getAttribute("aria-label")||
              node.textContent?.trim().slice(0,32)||"",
              left:Math.round(box.left),right:Math.round(box.right),
              top:Math.round(box.top),bottom:Math.round(box.bottom),
              height:Math.round(box.height),font:parseFloat(getComputedStyle(node).fontSize)};
          }),
        fieldOverflow:fields?fields.scrollWidth-fields.clientWidth:0,
        scrollableContent:scrollOwner.scrollHeight>scrollOwner.clientHeight+1,
        footer:panel?.querySelector(".modal-footer,.client-editor-footer,.product-detail-footer")
          ?(()=>{
            const box=panel.querySelector(".modal-footer,.client-editor-footer,.product-detail-footer").getBoundingClientRect();
            return {top:Math.round(box.top),bottom:Math.round(box.bottom)};
          })():null};
    });
    assert.ok(result.width>200 && result.top>=-1 &&
      result.bottom<=result.viewportHeight+1 &&
      result.left>=-1 && result.right<=result.viewportWidth+1,
      "Stage7 dialog escapes viewport "+label+": "+JSON.stringify(result));
    assert.equal(result.titleFont,18,
      "Stage7 modal title must use the shared 18px typography at 100% UI scale "+label+": "+JSON.stringify(result));
    assert.ok(result.closeHeight>=28 && result.closeHeight<=40,
      "Stage7 close button inconsistent "+label+": "+JSON.stringify(result));
    assert.ok(result.scrollBoxBottom<=result.bottom+2,
      "Stage7 scroll owner escapes modal "+label+": "+JSON.stringify(result));
    assert.ok(result.fieldOverflow<=3,
      "Stage7 fields overflow horizontally "+label+": "+JSON.stringify(result));
    assert.ok(result.controlAudit.every(c=>c.left>=result.left-2 && c.right<=result.right+2),
      "Stage7 visible control exceeds dialog width "+label+": "+JSON.stringify(result));
    assert.ok(result.controlAudit.filter(c=>c.tag==="button").every(c=>
      c.label.includes("도움말") ? c.height>=20 : c.height>=24),
      "Stage7 action button is too short "+label+": "+JSON.stringify(result));
    assert.ok(!result.scrollableContent || ["auto","scroll"].includes(result.scrollStyle),
      "Stage7 overflowing content cannot scroll "+label+": "+JSON.stringify(result));
    if(result.footer)assert.ok(result.footer.bottom<=result.bottom+2,
      "Stage7 action footer escapes modal "+label+": "+JSON.stringify(result));
    stage7Records.push({popup:label,...result});
    return result;
  };
  const nativeOpen=()=>navPage.locator("dialog.app-modal-layer[open]").last();
  const closeNative=async(dialog)=>{
    await dialog.getByRole("button",{name:"닫기 ×"}).click();
    await dialog.waitFor({state:"hidden"});
  };
  for(const mode of ["NORMAL","EMPTY","ERROR","BUSY","LONG","WARNING","SUCCESS","FAILURE","CANCEL"]){
    await popupSelect.selectOption("common");
    await navPage.locator("#dev-popup-state").selectOption(mode);
    await popupOpen.click();
    const dialog=nativeOpen();
    await dialog.waitFor();
    const entry=await measureStage7("common/"+mode,dialog);
    if(mode==="LONG")
      assert.ok(entry.scrollHeight>entry.clientHeight,
        "Long text should scroll inside common modal: "+JSON.stringify(entry));
    if(mode==="ERROR"||mode==="WARNING"||mode==="FAILURE")
      assert.ok(await dialog.getByRole("alert").count()>0,
        "Stage7 warning/error message is missing in "+mode);
    if(mode==="BUSY"){
      assert.equal(await dialog.getAttribute("aria-busy"),"true");
      await navPage.waitForFunction(()=>
        document.querySelector('dialog.developer-preview-dialog[open]')?.getAttribute("aria-busy")!=="true");
    }
    await closeNative(dialog);
  }
  for(const popup of ["correction","resolver","product-search","category","retail"]){
    console.log("STAGE7_MODAL_BEGIN",popup);
    await popupSelect.selectOption(popup);
    await popupOpen.click();
    const dialog=nativeOpen();
    try{
      await dialog.waitFor();
      if(popup==="retail"){
        await dialog.getByRole("textbox",{name:"수취인명",exact:true}).waitFor();
        await navPage.waitForFunction(()=>window.__navRetailPreflight>0);
      }
      assert.equal(await dialog.getByRole("alert").count(),0,
        "Native initialization error in "+popup+": "+(await dialog.getByRole("alert").allTextContents()).join(" | "));
      await measureStage7(popup,dialog);
      await closeNative(dialog);
    }catch(error){
      console.error("STAGE7_MODAL_FAILURE",JSON.stringify({popup,navErrors,
        dialogs:await navPage.locator("[role=dialog],dialog").allTextContents(),
        fixture:await navPage.locator("#ci-modal-fixture").textContent().catch(()=>null)}));
      throw error;
    }
  }
  await popupSelect.selectOption("manual");
  await popupOpen.click();
  const manual=navPage.getByRole("dialog",{name:"수동 분류"});
  await manual.waitFor();
  // The initial dialog is a Rust IPC loading shell; do not inspect its
  // geometry before the actual manual delivery grid has mounted.
  await manual.locator(".manual-grid-scroll").waitFor({state:"visible"});
  await navPage.waitForFunction(()=>window.__navManualQuantityReads>0 &&
    window.__navManualIssueReads>0 && window.__navManualDeliveryReads>0);
  await navPage.waitForFunction(()=>[...document.querySelectorAll(".manual-workspace .manual-footer button")]
    .some(button=>button.textContent.trim()==="초안에 적용"&&!button.disabled));
  assert.equal(await manual.getByRole("alert").count(),0,
    "Manual geometry is not valid evidence while native initialization is failing");
  const manualResult=await manual.evaluate(el=>{
    const box=el.getBoundingClientRect();
    const scroll=el.querySelector(".manual-grid-scroll");
    return {width:Math.round(box.width),height:Math.round(box.height),
      viewportWidth:window.innerWidth,viewportHeight:window.innerHeight,
      scrollPresent:!!scroll,scrollOverflow:scroll?getComputedStyle(scroll).overflowY:""};
  });
  assert.ok(manualResult.scrollPresent,"Manual classification requires an independent grid scrollbar");
  assert.ok((await navPage.evaluate(()=>window.__navRustManualInitializations??0))>0,
    "ManualClassification must await Rust initial_manual before rendering the grid");
  stage7Records.push({popup:"manual",...manualResult});
  await manual.getByRole("button",{name:"닫기 ×"}).click();
  await manual.waitFor({state:"hidden"});
  for(const [popup,button] of [["client","＋ 거래처 등록"],["product","상품 추가"]]){
    await popupSelect.selectOption(popup);
    await popupOpen.click();
    const workspace=navPage.locator(".developer-live-container");
    await workspace.waitFor();
    await workspace.getByRole("button",{name:button,exact:true}).click();
    if(popup==="product")await workspace.getByRole("button",{name:"직접 등록",exact:true}).click();
    const dialog=nativeOpen();
    await dialog.waitFor();
    await measureStage7(popup+"-editor",dialog);
    await closeNative(dialog);
    await navPage.getByRole("button",{name:"시험 화면 닫기"}).click();
  }
  const stage7Workbook=async(name,headers,values,sheetName="Sheet1")=>{
    const workbook=new ExcelJS.Workbook(),sheet=workbook.addWorksheet(sheetName);
    sheet.addRow(headers);
    sheet.addRow(values);
    return {name,mimeType:"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
      buffer:Buffer.from(await workbook.xlsx.writeBuffer())};
  };
  const registrationFile=await stage7Workbook("CI-product-registration.xlsx",
    ["최종 등록명","제조사 모델코드","브랜드","색상","구성 구분","규격",
      "판매 단위","상품군","카테고리 경로","도매가","반도매가","소매가","상품 링크","비고"],
    ["CI 미등록 제품","CI-TEST-1001","","검정","가방 미포함","","개",
      "반도스탠드","","1000","1300","1600","","합성 UI 검사용"],"상품 등록");
  const replyHeaders=["수하인명","수하인우편번호","수하인주소","수하인전화번호",
    "수하인핸드폰번호","택배수량","택배운임","운임구분","품목명","",
    "메시지","송하인명","(송)우편","(송)주소1","(송)전화","(송)핸드폰","운송장번호"];
  const replyCells=Array(17).fill("");
  replyCells[0]="CI 검증수취인";replyCells[2]="경기도 검증시 시험길 12";
  replyCells[3]="01012345678";replyCells[6]="3000";replyCells[16]="000012345678";
  const replyFile=await stage7Workbook("CI-factory-reply.xlsx",replyHeaders,replyCells);
  // Generated in memory: uploaded only to the detached browser mock, never saved.
  for(const popup of ["registration","reply","receipt"]){
    await popupSelect.selectOption(popup);
    await popupOpen.click();
    const work=navPage.locator(".developer-live-container");
    await work.waitFor();
    const preview=await work.evaluate(el=>({
      visible:el.getBoundingClientRect().width>0,
      content:el.textContent?.trim().slice(0,90)??""
    }));
    assert.ok(preview.visible,"Developer workflow preview not shown: "+popup);
    if(popup==="registration"){
      await work.getByRole("button",{name:"엑셀 대량 등록",exact:true}).click();
      const dialog=nativeOpen();
      await dialog.waitFor();
      await dialog.locator('input[type="file"]').setInputFiles(registrationFile);
      await dialog.locator(".registration-preview").first().waitFor();
      assert.ok((await navPage.evaluate(()=>window.__navRustRegistrationPreviews??0))>0,
        "Bulk registration preview must use Rust preview_registration_rows");
      await measureStage7(popup+"-workbook-review",dialog);
      await closeNative(dialog);
    }else if(popup==="reply"){
      await work.locator('input[type="file"]').setInputFiles(replyFile);
      const dialog=nativeOpen();
      await dialog.waitFor();
      assert.equal(await dialog.getByRole("button",{name:/DB 백업 후 회신/}).isDisabled(),true,
        "Synthetic factory preview must never allow production commit");
      assert.ok((await navPage.evaluate(()=>window.__navRustFactoryReplyPreviews??0))>0,
        "Factory reply review must invoke native analyze_factory_reply");
      await measureStage7(popup+"-workbook-review",dialog);
      await closeNative(dialog);
    }else{
      await work.getByRole("button",{name:"감사 기록 열기",exact:true}).click();
      const dialog=nativeOpen();
      await dialog.waitFor();
      await dialog.getByText("ci-modal-audit",{exact:false}).waitFor();
      assert.ok(await navPage.evaluate(()=>window.__navModalArchiveReads>0));
      await measureStage7(popup+"-dialog",dialog);
      await closeNative(dialog);
    }
    await navPage.getByRole("button",{name:"시험 화면 닫기"}).click();
  }
  await unmountModalFixture();
  // A second set of real dialogs is reachable from category and freight
  // management, rather than the developer workbench's default previews.
  await navMenu.getByRole("button",{name:"상품 관리",exact:true}).click();
  await navPage.getByRole("navigation",{name:"상품 관리 메뉴"})
    .getByRole("button",{name:"카테고리 관리",exact:true}).click();
  await navPage.getByRole("button",{name:"+ 하위 분류 추가",exact:true}).first().click();
  let operationDialog=nativeOpen();
  await operationDialog.waitFor();
  await measureStage7("category-add",operationDialog);
  await closeNative(operationDialog);
  await navMenu.getByRole("button",{name:"운임 관리",exact:true}).click();
  await navPage.getByRole("button",{name:"동급 그룹 운임표",exact:true}).click();
  const groupRow=navPage.locator(".shipping-rates table tbody tr").filter({hasText:"검증용 배송 그룹"}).first();
  for(const [button,label] of [["운임 수정","shipping-group-rate"],["삭제","shipping-group-delete"]]){
    await groupRow.getByRole("button",{name:button,exact:true}).click();
    const dialog=nativeOpen();
    await dialog.waitFor();
    await measureStage7(label,dialog);
    await closeNative(dialog);
  }
  console.log("STAGE7_MODAL_AUDIT",JSON.stringify(stage7Records));
  assert.equal(stage7Records.length,23,
    "Stage7 modal workbench inventory changed without audit coverage");
  console.log("PASS: isolated browser fixture common modes and all 12 popup entries audited");

  // Stage 8: exercise the REAL settings control that drives --ui-scale. Check
  // the whole outer frame, semantic list owner, and native modal boundaries.
  const stage8ViewportSizes=[
    {width:1920,height:1080},
    {width:1600,height:900},
    {width:1280,height:800},
    {width:1024,height:700},
  ];
  const stage8Scales=[90,100,110,125];
  const stage8Screens=[
    ["상품 관리",".product-list-workspace .price-table-scroll"],
    ["운임 관리",".shipping-product-list .shipping-table-scroll"],
    ["거래처 관리",".management-scroll"],
    ["설정",".settings-tab-panels"],
    ["엑셀 관리",".excel-table-scroll"],
    ["일일 결산",".daily-settlement"],
    ["주문 내역",".order-history-list"],
  ];
  const stage8Results=[];
  const stage8Measure=async(context,innerSelector)=>{
    const actual=await navPage.evaluate((selector)=>{
      const box=(s)=>document.querySelector(s);
      const shell=box(".hub-shell-scroll");
      const root=box(".hub-main-content > .management-container");
      const inside=box(selector);
      const body=document.scrollingElement;
      if(!shell||!root||!inside)return {missing:{shell:!!shell,root:!!root,inside:!!inside}};
      const rootRect=root.getBoundingClientRect();
      const innerRect=inside.getBoundingClientRect();
      return {shellY:shell.scrollHeight-shell.clientHeight,
        rootY:root.scrollHeight-root.clientHeight,
        bodyY:(body?.scrollHeight??0)-window.innerHeight,
        rootBottom:Math.round(rootRect.bottom),
        innerBottom:Math.round(innerRect.bottom),
        innerHeight:Math.round(innerRect.height),
        innerOverflow:getComputedStyle(inside).overflowY,
        horizontalShellOverflow:shell.scrollWidth-shell.clientWidth,
        scale:Number(getComputedStyle(document.documentElement).getPropertyValue("--ui-scale"))};
    },innerSelector);
    assert.ok(!actual.missing,context+" missing work area: "+JSON.stringify(actual));
    console.log("STAGE8_SAMPLE",JSON.stringify({context,...actual}));
    assert.ok(actual.shellY<=3,context+" has outer shell vertical scrollbar: "+JSON.stringify(actual));
    assert.ok(actual.rootY<=3,context+" has page-level vertical overflow: "+JSON.stringify(actual));
    assert.ok(actual.bodyY<=3,context+" has document-level vertical scrollbar: "+JSON.stringify(actual));
    assert.ok(actual.innerBottom<=actual.rootBottom+3,
      context+" inner workspace extends outside page: "+JSON.stringify(actual));
    assert.ok(actual.innerHeight>=24,
      context+" inner workspace shrank to unusable height: "+JSON.stringify(actual));
    return actual;
  };
  const stage8CheckModal=async(kind,open,close)=>{
    await open();
    const dialog=navPage.locator("dialog.app-modal-layer[open]").last();
    await dialog.waitFor();
    const metrics=await dialog.evaluate(el=>{
      const frame=el.getBoundingClientRect();
      const panel=el.querySelector(":scope > .modal");
      const title=panel?.querySelector(":scope > header h2");
      const closeButton=panel?.querySelector(":scope > header button");
      const owner=panel?.querySelector(".client-editor-body, .product-detail-body")
        ??panel?.querySelector(".modal-fields")??panel;
      const scroll=owner.getBoundingClientRect();
      const controls=[...panel.querySelectorAll("input:not([type=hidden]), select, textarea, button")]
        .filter(x=>getComputedStyle(x).display!=="none"&&x.getBoundingClientRect().width>0);
      return {width:Math.round(frame.width),top:Math.round(frame.top),bottom:Math.round(frame.bottom),
        left:Math.round(frame.left),right:Math.round(frame.right),
        titleSize:title?parseFloat(getComputedStyle(title).fontSize):0,
        closeHeight:closeButton?Math.round(closeButton.getBoundingClientRect().height):0,
        overflow:getComputedStyle(owner).overflowY,
        scrollBottom:Math.round(scroll.bottom),
        overhang:controls.reduce((max,control)=>{
          const r=control.getBoundingClientRect();
          return Math.max(max,frame.left-r.left,r.right-frame.right);
        },0),
        viewportHeight:window.innerHeight,viewportWidth:window.innerWidth};
    });
    const label=kind+" at "+(await navPage.evaluate(()=>getComputedStyle(document.documentElement).getPropertyValue("--ui-scale")))+
      " / "+(await navPage.evaluate(()=>window.innerWidth+"x"+window.innerHeight));
    console.log("STAGE8_MODAL",JSON.stringify({label,...metrics}));
    assert.ok(metrics.top>=-2 && metrics.bottom<=metrics.viewportHeight+2,
      label+" modal exceeds vertical viewport: "+JSON.stringify(metrics));
    assert.ok(metrics.left>=-2&&metrics.right<=metrics.viewportWidth+2,
      label+" modal exceeds horizontal viewport: "+JSON.stringify(metrics));
    assert.ok(metrics.scrollBottom<=metrics.bottom+2,
      label+" modal scroll content extends below frame: "+JSON.stringify(metrics));
    assert.ok(metrics.overhang<=3,
      label+" modal controls are horizontally clipped: "+JSON.stringify(metrics));
    assert.ok(Math.abs(metrics.titleSize-18*metricsScale())<=.25,
      label+" title did not follow UI scale: "+JSON.stringify(metrics));
    function metricsScale(){return Number(label.split(" at ")[1].split(" / ")[0])}
    await close(dialog);
    return metrics;
  };
  for(const scale of stage8Scales){
    await navMenu.getByRole("button",{name:"설정",exact:true}).click();
    await navPage.getByRole("tab",{name:"기본 설정"}).click();
    await navPage.getByRole("combobox",{name:"전체 UI 크기"}).selectOption(String(scale));
    await navPage.waitForFunction(expected=>
      Math.abs(Number(getComputedStyle(document.documentElement).getPropertyValue("--ui-scale"))-expected)<.001,
      scale/100);
    for(const viewport of stage8ViewportSizes){
      await navPage.setViewportSize(viewport);
      for(const [menu,selector] of stage8Screens){
        await navMenu.getByRole("button",{name:menu,exact:true}).click();
        await navPage.locator(selector).first().waitFor({state:"visible"});
        const context=menu+" "+viewport.width+"x"+viewport.height+" "+scale+"%";
        const measure=await stage8Measure(context,selector);
        stage8Results.push({context,...measure});
      }
      await navMenu.getByRole("button",{name:"운임 관리",exact:true}).click();
      await navPage.getByRole("button",{name:"동급 배송 그룹 지정",exact:true}).click();
      const subContext="배송 그룹 지정 "+viewport.width+"x"+viewport.height+" "+scale+"%";
      stage8Results.push({context:subContext,...await stage8Measure(subContext,
        ".shipping-assignment-list .shipping-table-scroll")});
      await navMenu.getByRole("button",{name:"상품 관리",exact:true}).click();
      await stage8CheckModal("상품 상세",
        async()=>navPage.locator(".product-prices tbody tr").first()
          .getByRole("button",{name:"상세 관리"}).click(),
        async dialog=>{await dialog.getByRole("button",{name:"닫기 ×"}).click();
          await dialog.waitFor({state:"hidden"});});
      await navMenu.getByRole("button",{name:"거래처 관리",exact:true}).click();
      await stage8CheckModal("거래처 상세",
        async()=>navPage.locator(".client-table tbody tr").filter({hasText:"검증악기"}).first().click(),
        async dialog=>{await dialog.getByRole("button",{name:"닫기 ×"}).click();
          await dialog.waitFor({state:"hidden"});});
      // All secondary tabs are covered at both viewport extremes and both
      // UI-scale extremes. This supplements 128 primary page combinations.
      if((scale===90||scale===125)&&(viewport.width===1920||viewport.width===1024)){
        const extraTabs=[
          ["상품 관리","상품 관리 메뉴",
            [["카테고리 관리",".management-scroll"],
              ["모델군 관리",".management-scroll"],
              ["별칭 관리",".management-scroll"],
              ["브랜드 관리",".management-scroll"]]],
          ["운임 관리",null,
            [["동급 그룹 운임표",".shipping-rates"],
              ["조합 / 기준 이력",".shipping-rates"]]],
          ["엑셀 관리",null,
            [["공장 엑셀 대기",".excel-table-scroll"],
              ["매장 발송 대기",".excel-table-scroll"],
              ["엑셀 작성 이력",".excel-table-scroll"]]],
          ["거래처 관리",null,
            [["자동 메시지 편집",".management-scroll"]]],
        ];
        for(const [parent,tabMenu,tabs] of extraTabs){
          await navMenu.getByRole("button",{name:parent,exact:true}).click();
          for(const [tab,selector] of tabs){
            const source=tabMenu
              ? navPage.getByRole("navigation",{name:tabMenu})
              : navPage;
            await source.getByRole("button",{name:tab,exact:true}).click();
            const context=parent+" / "+tab+" "+viewport.width+"x"+viewport.height+" "+scale+"%";
            await navPage.locator(selector).first().waitFor({state:"visible"});
            stage8Results.push({context,...await stage8Measure(context,selector)});
          }
        }
        await mountModalFixture();
        await navPage.locator("#dev-popup").selectOption("common");
        await navPage.locator("#dev-popup-state").selectOption("LONG");
        await stage8CheckModal("긴 내용 공통 모달",
          async()=>navPage.getByRole("button",{name:"선택한 실제 화면 열기"}).click(),
          async dialog=>{await dialog.getByRole("button",{name:"닫기 ×"}).click();
            await dialog.waitFor({state:"hidden"});});
        await unmountModalFixture();
      }
    }
  }
  await navPage.setViewportSize({width:1520,height:1000});
  await navMenu.getByRole("button",{name:"설정",exact:true}).click();
  await navPage.getByRole("tab",{name:"기본 설정"}).click();
  await navPage.getByRole("combobox",{name:"전체 UI 크기"}).selectOption("100");
  await navPage.waitForFunction(()=>Math.abs(
    Number(getComputedStyle(document.documentElement).getPropertyValue("--ui-scale"))-1)<.001);
  console.log("STAGE8_MATRIX",JSON.stringify({scales:stage8Scales,viewports:stage8ViewportSizes,
    primaryScreens:stage8Screens.length+1,extraTabChecks:40,samples:stage8Results.length,
    horizontalShellScrollAllowed:true,results:stage8Results}));
  assert.equal(stage8Results.length,stage8Scales.length*stage8ViewportSizes.length*(stage8Screens.length+1)+40);
  console.log("PASS: Stage8 viewport/UI-scale matrix bounds all navigation pages and editor modals");


  // Stage 8 follow-up: the reception desk was absent from the original
  // 4-scale x 4-viewport matrix. Keep the actual Kakao reservation and
  // horizontally scrollable three-column workspace intact.
  const followupReception = [];
  const followupScale = async (value) => {
    await navMenu.getByRole("button", {name:"설정",exact:true}).click();
    await navPage.getByRole("tab", {name:"기본 설정"}).click();
    await navPage.getByRole("combobox", {name:"전체 UI 크기"}).selectOption(String(value));
    await navPage.waitForFunction(expected =>
      Math.abs(Number(getComputedStyle(document.documentElement).getPropertyValue("--ui-scale"))-expected)<.001,
      value/100);
  };
  for (const scale of stage8Scales) {
    await followupScale(scale);
    for (const viewport of stage8ViewportSizes) {
      await navPage.setViewportSize(viewport);
      await navMenu.getByRole("button", {name:"접수",exact:true}).click();
      const live = navPage.locator(".hub-live-workspace");
      await live.waitFor({state:"visible"});
      const sample = await live.evaluate(el => {
        const outer=document.querySelector(".hub-shell-scroll");
        const inner=el.querySelector(".hub-panels");
        const scroll=el.querySelector(".hub-workspace-scroll");
        const stack=el.querySelector(".hub-reception-stack");
        const slots=inner ? [...inner.querySelectorAll(":scope > .hub-panel-slot")] : [];
        const body=document.scrollingElement;
        const bound=e=>{const r=e.getBoundingClientRect();
          return {left:Math.round(r.left),right:Math.round(r.right),
            top:Math.round(r.top),bottom:Math.round(r.bottom),
            width:Math.round(r.width),height:Math.round(r.height)};};
        return {
          shellY:outer ? outer.scrollHeight-outer.clientHeight : null,
          bodyY:body ? body.scrollHeight-window.innerHeight : null,
          scale:Number(getComputedStyle(document.documentElement).getPropertyValue("--ui-scale")),
          viewport:{width:window.innerWidth,height:window.innerHeight},
          live:bound(el),stack:stack?bound(stack):null,
          slotCount:slots.length,slots:slots.map(bound),
          internalHorizontalScroll:scroll ? scroll.scrollWidth-scroll.clientWidth : null,
          outerHorizontalScroll:outer ? outer.scrollWidth-outer.clientWidth : null,
          sourcePresent:!!el.querySelector(".source-pane, .source-document"),
          messagePresent:!!el.querySelector(".hub-slot-1 .hub-portal-target"),
          workflowPresent:!!el.querySelector(".hub-management .workflow-board"),
        };
      });
      const context="접수 "+viewport.width+"x"+viewport.height+" "+scale+"%";
      assert.ok(sample.slotCount===3 && sample.sourcePresent &&
        sample.messagePresent && sample.workflowPresent,
        context+" missing a reception panel: "+JSON.stringify(sample));
      assert.ok(sample.slots.every(s=>s.width>=80 && s.height>=120) &&
        sample.stack && sample.stack.height>=180,
        context+" unusable reception column: "+JSON.stringify(sample));
      assert.ok(sample.shellY<=3 && sample.bodyY<=3 &&
        sample.live.bottom<=viewport.height+3,
        context+" reception escapes viewport vertically: "+JSON.stringify(sample));
      followupReception.push({context,...sample});
      console.log("STAGE8_FOLLOWUP_RECEPTION",JSON.stringify({context,...sample}));
    }
  }
  assert.equal(followupReception.length,16,"Every reception scale/viewport combination must run");

  // Stage 8 usability: a bounded list is only useful when its LAST record and
  // action remain reachable. Exercise actual controls without saving any data.
  const followupLists=[];
  const followupDialogs=[];
  const followupRisks=[];
  const lastRowProbe=async(label,selector)=>{
    const element=navPage.locator(selector).first();
    await element.waitFor({state:"visible"});
    const sample=await element.evaluate(el=>{
      const rows=[...el.querySelectorAll("tbody tr")];
      const last=rows.at(-1);
      if(!last)return {missingRows:true};
      el.scrollTop=el.scrollHeight;
      el.scrollLeft=el.scrollWidth;
      const frame=el.getBoundingClientRect(),lastBox=last.getBoundingClientRect();
      const rowHeight=rows.length?rows[Math.floor(rows.length/2)].getBoundingClientRect().height:0;
      const visible=rows.filter(r=>{
        const b=r.getBoundingClientRect();
        return Math.min(b.bottom,frame.bottom)-Math.max(b.top,frame.top)>Math.min(14,b.height/2);
      }).length;
      const text=last.querySelector("td:nth-child(2)");
      return {rowCount:rows.length,visibleRows:visible,viewHeight:Math.round(frame.height),
        rowHeight:Math.round(rowHeight),lastTop:Math.round(lastBox.top),
        lastBottom:Math.round(lastBox.bottom),viewTop:Math.round(frame.top),
        viewBottom:Math.round(frame.bottom),
        scrollTop:el.scrollTop,scrollEnd:el.scrollHeight-el.clientHeight,
        horizontalScrollable:el.scrollWidth>el.clientWidth+2,
        endReachable:lastBox.top<frame.bottom && lastBox.bottom>frame.top,
        nameWidth:text?Math.round(text.getBoundingClientRect().width):null,
        nameScrollWidth:text?text.scrollWidth:null};
    });
    assert.ok(!sample.missingRows && sample.rowCount>10,
      label+" list lost real fixture rows: "+JSON.stringify(sample));
    assert.ok(sample.endReachable && sample.scrollTop>=sample.scrollEnd-3,
      label+" last record cannot be reached by list scroll: "+JSON.stringify(sample));
    assert.ok(sample.visibleRows>=1,
      label+" has no visible usable record: "+JSON.stringify(sample));
    if(sample.visibleRows<3 || sample.viewHeight<140){
      const flag={label,reason:"Fewer than 3 visible rows or list under 140px",...sample};
      followupRisks.push(flag);
      console.log("STAGE8_FOLLOWUP_DENSITY_RISK",JSON.stringify(flag));
    }
    followupLists.push({label,...sample});
    console.log("STAGE8_FOLLOWUP_LIST",JSON.stringify({label,...sample}));
  };
  const closeFollowupModal=async(dialog)=>{
    await dialog.getByRole("button",{name:"닫기 ×"}).click();
    await dialog.waitFor({state:"hidden"});
  };
  const extremeScales=[90,125];
  const extremeViewports=[
    {width:1920,height:1080},{width:1024,height:700},
  ];
  for(const scale of extremeScales){
    await followupScale(scale);
    for(const viewport of extremeViewports){
      await navPage.setViewportSize(viewport);
      const suffix=" "+viewport.width+"x"+viewport.height+" "+scale+"%";

      await navMenu.getByRole("button",{name:"상품 관리",exact:true}).click();
      await lastRowProbe("상품 관리"+suffix,".product-list-workspace .price-table-scroll");
      await navPage.locator(".product-prices tbody tr").last()
        .getByRole("button",{name:"상세 관리"}).click();
      let opened=navPage.locator("dialog.app-modal-layer[open]").last();
      await opened.waitFor();
      await closeFollowupModal(opened);

      await navMenu.getByRole("button",{name:"운임 관리",exact:true}).click();
      await lastRowProbe("상품별 운임"+suffix,".shipping-product-list .shipping-table-scroll");
      await navPage.locator(".shipping-product-list tbody tr").last()
        .getByRole("button",{name:/기본 운임 설정|그룹 기준 편집/}).first().click();
      opened=navPage.locator("dialog.app-modal-layer[open]").last();
      await opened.waitFor();
      await closeFollowupModal(opened);

      await navPage.getByRole("button",{name:"동급 배송 그룹 지정",exact:true}).click();
      await lastRowProbe("배송 그룹 지정"+suffix,
        ".shipping-assignment-list .shipping-table-scroll");
      const assignmentSpace=await navPage.locator(".shipping-manager").evaluate(root=>{
        const names={
          heading:":scope > .page-heading",summary:":scope > .shipping-stats",
          tabs:":scope > .shipping-tabs",search:".shipping-assignment-list > .shipping-tools",
          bulk:".shipping-assignment-list > .shipping-bulk",
          list:".shipping-assignment-list > .shipping-table-scroll",
          savebar:".shipping-assignment-list > .shipping-savebar",
        };
        const measures=Object.fromEntries(Object.entries(names).map(([key,selector])=>{
          const el=root.querySelector(selector);
          if(!el)return [key,null];
          const r=el.getBoundingClientRect(),css=getComputedStyle(el);
          return [key,{height:Math.round(r.height),top:Math.round(r.top),
            bottom:Math.round(r.bottom),marginTop:css.marginTop,
            marginBottom:css.marginBottom,paddingTop:css.paddingTop,
            paddingBottom:css.paddingBottom,display:css.display}];
        }));
        return {width:Math.round(root.getBoundingClientRect().width),
          height:Math.round(root.getBoundingClientRect().height),measures};
      });
      console.log("STAGE8_ASSIGNMENT_SPACE",JSON.stringify({scale,
        viewport:viewport.width+"x"+viewport.height,...assignmentSpace}));
      if(viewport.width===1024){
        const controls=await navPage.locator(".shipping-assignment-list > .shipping-tools")
          .evaluate(el=>{
            const search=el.querySelector(".management-search-field")?.getBoundingClientRect();
            const filter=el.querySelector(":scope > select")?.getBoundingClientRect();
            const frame=el.getBoundingClientRect();
            return {search:search&&{top:search.top,bottom:search.bottom,right:search.right},
              filter:filter&&{top:filter.top,bottom:filter.bottom,right:filter.right},
              toolbarRight:frame.right};
          });
        assert.ok(controls.search && controls.filter &&
          Math.abs(controls.search.top-controls.filter.top)<=3 &&
          controls.search.right<=controls.filter.right &&
          controls.filter.right<=controls.toolbarRight+2,
          "Freight search and filter must fit on one aligned row: "+JSON.stringify({scale,viewport,controls}));
      }
      if(scale===125 && viewport.width===1024 && viewport.height===700){
        const last=followupLists.at(-1);
        assert.ok(last.visibleRows>=4 && last.viewHeight>=165,
          "Short-window freight assignment must expose at least four editable rows: "+
          JSON.stringify({last,space:assignmentSpace}));
      }
      const finalSelect=navPage.locator(".shipping-assignment-list tbody tr").last().locator("select");
      await finalSelect.focus();
      assert.equal(await finalSelect.evaluate(el=>document.activeElement===el),true,
        "Last shipping-group row select cannot receive focus "+suffix);

      // These risky dialogs are real business components, opened without writes.
      await navPage.getByRole("button",{name:"상품별 기본 운임",exact:true}).click();
      const freight=await stage8CheckModal("상품별 운임 설정",
        async()=>navPage.locator(".shipping-product-list tbody tr").first()
          .getByRole("button",{name:/기본 운임 설정|그룹 기준 편집/}).first().click(),
        closeFollowupModal);
      followupDialogs.push({kind:"freight",scale,viewport,...freight});

      await mountModalFixture();
      for(const [id,name] of [["correction","공장 전달 후 정정 요청"],["category","카테고리 선택"]]){
        await navPage.locator("#dev-popup").selectOption(id);
        const measured=await stage8CheckModal(name,
          async()=>navPage.getByRole("button",{name:"선택한 실제 화면 열기"}).click(),
          closeFollowupModal);
        followupDialogs.push({kind:id,scale,viewport,...measured});
      }
      // Manual classification is a dedicated dialog-role workspace, NOT a
      // native Modal. Its outer bounds and table scroll owner must be measured.
      await navPage.locator("#dev-popup").selectOption("manual");
      await navPage.getByRole("button",{name:"선택한 실제 화면 열기"}).click();
      const manual=navPage.getByRole("dialog",{name:"수동 분류"}).last();
      await manual.waitFor();
      await manual.locator(".manual-grid-scroll").waitFor({state:"visible"});
      const manualSample=await manual.evaluate(el=>{
        const r=el.getBoundingClientRect();
        const table=el.querySelector(".manual-grid-scroll");
        const tableRect=table?.getBoundingClientRect();
        const close=[...el.querySelectorAll("button")].find(b=>b.textContent?.includes("닫기"));
        const closeRect=close?.getBoundingClientRect();
        return {left:r.left,right:r.right,top:r.top,bottom:r.bottom,
          viewportWidth:window.innerWidth,viewportHeight:window.innerHeight,
          tableHeight:tableRect?.height??0,tableOverflow:table?getComputedStyle(table).overflowY:"",
          closeVisible:!!closeRect&&closeRect.bottom>0&&closeRect.top<window.innerHeight};
      });
      followupDialogs.push({kind:"manual",scale,viewport,...manualSample});
      const manualVisible=manualSample.top>=-2 &&
        manualSample.bottom<=manualSample.viewportHeight+2 &&
        manualSample.closeVisible && manualSample.tableHeight>=24;
      if(!manualVisible){
        const risk={label:"수동 분류"+suffix,reason:"Manual workspace cannot fit viewport or close is unreachable",...manualSample};
        followupRisks.push(risk);
        console.log("STAGE8_FOLLOWUP_MANUAL_RISK",JSON.stringify(risk));
      }
      await manual.getByRole("button",{name:"닫기 ×"}).click();
      await manual.waitFor({state:"hidden"});
      await unmountModalFixture();

      // The three-choice unsaved edit prompt is a distinct native dialog.
      await navMenu.getByRole("button",{name:"운임 관리",exact:true}).click();
      await navPage.getByRole("button",{name:"동급 그룹 운임표",exact:true}).click();
      const unsavedName=navPage.getByRole("textbox",{name:"새 배송 그룹명"});
      await unsavedName.fill("CI 임시 저장 확인 화면 / 수정하지 않음");
      await navMenu.getByRole("button",{name:"상품 관리",exact:true}).click();
      const decision=navPage.locator("dialog.app-action-dialog[open]").last();
      await decision.waitFor();
      const decisionSample=await decision.evaluate(el=>{
        const r=el.getBoundingClientRect();
        const x=parseFloat(getComputedStyle(document.documentElement)
          .getPropertyValue("--kakao-reserved-width"))||0;
        const controls=[...el.querySelectorAll("button")].map(b=>{
          const c=b.getBoundingClientRect();
          return {left:c.left,right:c.right,top:c.top,bottom:c.bottom};
        });
        return {left:r.left,right:r.right,top:r.top,bottom:r.bottom,
          width:r.width,viewportWidth:window.innerWidth,viewportHeight:window.innerHeight,
          kakaoReserved:x,centerError:Math.abs((r.left+r.right)/2-(x+(window.innerWidth-x)/2)),
          controlsVisible:controls.every(c=>c.left>=r.left-2&&c.right<=r.right+2&&
            c.top>=r.top-2&&c.bottom<=r.bottom+2)};
      });
      assert.ok(decisionSample.left>=-2 &&
        decisionSample.right<=decisionSample.viewportWidth+2 &&
        decisionSample.top>=-2 &&
        decisionSample.bottom<=decisionSample.viewportHeight+2 &&
        decisionSample.controlsVisible && decisionSample.centerError<=4,
        "Unsaved edit decision is clipped or off-center "+suffix+": "+JSON.stringify(decisionSample));
      followupDialogs.push({kind:"save-decision",scale,viewport,...decisionSample});
      await decision.getByRole("button",{name:"취소",exact:true}).click();
      await unsavedName.fill("");
    }
  }
  await followupScale(100);
  await navPage.setViewportSize({width:1520,height:1000});
  assert.equal(followupLists.length,12,"Last-record access matrix is incomplete");
  assert.equal(followupDialogs.length,20,"High-risk modal matrix is incomplete");
  console.log("STAGE8_FOLLOWUP_SUMMARY",JSON.stringify({
    reception:followupReception.length,lists:followupLists.length,
    dialogs:followupDialogs.length,densityRisks:followupRisks,
    windowsNativeVerified:false,changesToBusinessData:0,
  }));


  // No-op editing contract: opening, focusing, retyping the original value,
  // and closing an editor must never bring up a Save Changes decision.
  // This exercises production React screens with an isolated mock IPC state.
  const cleanEditorChecks=[];
  const closeCleanDialog=async(label)=>{
    const dialog=navPage.locator("dialog.app-modal-layer[open]").last();
    await dialog.getByRole("button",{name:"닫기 ×"}).click();
    await dialog.waitFor({state:"hidden",timeout:5000});
    assert.equal(await navPage.locator("dialog.app-action-dialog[open]").count(),0,
      label+": no-op editor unexpectedly prompted to save");
    cleanEditorChecks.push(label);
  };

  await navMenu.getByRole("button",{name:"상품 관리",exact:true}).click();
  await navPage.locator(".product-prices tbody tr").first()
    .getByRole("button",{name:"상세 관리"}).click();
  const productEdit=navPage.locator("dialog.app-modal-layer[open]").last();
  const productDescription=productEdit.getByRole("textbox",{name:"상품설명"});
  const originalDescription=await productDescription.inputValue();
  await productDescription.fill(originalDescription+" 임시검사");
  await productDescription.fill(originalDescription);
  await closeCleanDialog("상품 상세 / 원상복구");

  await navMenu.getByRole("button",{name:"거래처 관리",exact:true}).click();
  await navPage.locator(".client-table tbody tr")
    .filter({hasText:"검증악기"}).first().click();
  const clientEdit=navPage.locator("dialog.app-modal-layer[open]").last();
  const clientName=clientEdit.getByRole("textbox",{name:"거래처명",exact:true});
  const originalClientName=await clientName.inputValue();
  await clientName.fill(originalClientName+" 임시검사");
  await clientName.fill(originalClientName);
  await closeCleanDialog("거래처 상세 / 원상복구");

  await navMenu.getByRole("button",{name:"운임 관리",exact:true}).click();
  await navPage.getByRole("button",{name:"상품별 기본 운임",exact:true}).click();
  await navPage.locator(".shipping-product-list tbody tr").last()
    .getByRole("button",{name:/기본 운임 설정|그룹 기준 편집/}).first().click();
  const freightEdit=navPage.locator("dialog.app-modal-layer[open]").last();
  const freightMemo=freightEdit.getByRole("textbox",{name:"직원 참고 메모"});
  const originalFreightMemo=await freightMemo.inputValue();
  await freightMemo.fill(originalFreightMemo+" 임시검사");
  await freightMemo.fill(originalFreightMemo);
  await closeCleanDialog("상품별 운임 / 원상복구");

  await navPage.getByRole("button",{name:"동급 그룹 운임표",exact:true}).click();
  const groupRowForCleanTest=navPage.locator(".shipping-rates table tbody tr")
    .filter({hasText:"검증용 배송 그룹"}).first();
  await groupRowForCleanTest.getByRole("button",{name:"운임 수정",exact:true}).click();
  await closeCleanDialog("동급 그룹 운임 / 무편집");

  const shippingWhitespace=navPage.getByRole("textbox",{name:"새 배송 그룹명"});
  await shippingWhitespace.fill("   ");
  await navMenu.getByRole("button",{name:"상품 관리",exact:true}).click();
  assert.equal(await navPage.locator("dialog.app-action-dialog[open]").count(),0,
    "Whitespace-only unregistered freight group name incorrectly counted as edited");
  cleanEditorChecks.push("미등록 배송 그룹명 / 공백");

  await navPage.getByRole("navigation",{name:"상품 관리 메뉴"})
    .getByRole("button",{name:"모델군 관리",exact:true}).click();
  await navPage.locator("#new-color-group").fill("   ");
  await navMenu.getByRole("button",{name:"거래처 관리",exact:true}).click();
  assert.equal(await navPage.locator("dialog.app-action-dialog[open]").count(),0,
    "Whitespace-only color guidance group name incorrectly counted as edited");
  cleanEditorChecks.push("대표색상 신규 그룹명 / 공백");

  await navPage.getByRole("button",{name:"자동 메시지 편집",exact:true}).click();
  const defaultTemplate=navPage.getByRole("textbox",{name:"선택한 자동 메시지 편집"});
  const displayedTemplate=await defaultTemplate.inputValue();
  await defaultTemplate.fill(displayedTemplate);
  await navMenu.getByRole("button",{name:"설정",exact:true}).click();
  assert.equal(await navPage.locator("dialog.app-action-dialog[open]").count(),0,
    "Re-entering an identical displayed template produced a false edit");
  cleanEditorChecks.push("자동 메시지 / 표시 기본값 재입력");

  await navPage.getByRole("tab",{name:"기본 설정"}).click();
  const operatorName=navPage.getByRole("textbox",{name:"작업자 이름"});
  const initialOperatorName=await operatorName.inputValue();
  await operatorName.fill(initialOperatorName+" 임시검사");
  await operatorName.fill(initialOperatorName);
  await navPage.getByRole("tab",{name:"파일 관리"}).click();
  assert.equal(await navPage.locator(".settings-unsaved-modal[open]").count(),0,
    "Restored settings input unexpectedly requested save");
  cleanEditorChecks.push("설정 / 원상복구");

  assert.equal(cleanEditorChecks.length,8);
  console.log("CLEAN_EDITOR_NOOP_AUDIT",JSON.stringify({passed:cleanEditorChecks,
    checks:cleanEditorChecks.length,savePrompts:0,mockBusinessWrites:0}));

  assert.deepEqual(navErrors,[],"Navigation React errors: "+navErrors.join("\n"));
  await navPage.close();
  assert.deepEqual(pageErrors, [], "React runtime errors: " + pageErrors.join("\n"));
  console.log("PASS: audit UI, docking, STORE, official URL, isolated current-component modal tests (mock IPC)");
} finally {
  if (browser) await browser.close();
  server.kill("SIGTERM");
}
