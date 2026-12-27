#!/usr/bin/env node
/**
 * BANDO HUB visual verification gate.
 * A green build/contract test is NEVER a visual acceptance result.
 * This gate fails closed until a human-reviewed, version-bound screenshot
 * record exists for every changed UI source.
 */
import { readFileSync, existsSync, readdirSync, appendFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { inflateSync } from "node:zlib";
import { resolve, dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

export const REQUIRED_CHECKS = [
  "noClipping", "footerVisible", "scrollReachable", "inputReadable",
  "alignment", "interaction", "hoverAndFocus",
];

export function isUiSource(filename) {
  const f = filename.replaceAll("\\", "/");
  // Retired React/Tauri screens are not operational egui UI sources.
  // Prefer conservative coverage: a newly named egui control must not evade
  // the gate just because it lacks a known "_manager" or "_view" suffix.
  // Exclude only explicitly reviewed pure data/transport modules.
  if (!/^egui-app\/src\/(?:[^/]+\/)*[^/]+\.rs$/.test(f)) return false;
  // Exact paths only. These reviewed modules perform storage, workbook
  // processing or background orchestration, not widget rendering.
  // factory_reply_inbox uses Context solely to request repaint.
  const transportOnly = new Set([
    "egui-app/src/gateway.rs", "egui-app/src/pricing_basis.rs",
    "egui-app/src/preview_store.rs", "egui-app/src/reception_service.rs",
    "egui-app/src/business_state.rs", "egui-app/src/excel_service.rs",
    "egui-app/src/order_history_memo.rs", "egui-app/src/settings_store.rs",
    "egui-app/src/factory_reply_inbox.rs",
  ]);
  return !transportOnly.has(f);
}
export function isAuditFile(filename) {
  return /^docs\/ui-visual-verification\/audits\/[a-z0-9][a-z0-9-]*\.json$/.test(filename.replaceAll("\\", "/"));
}

/**
 * Rust files often colocate UI and #[cfg(test)] modules. A diff wholly inside
 * a test-only module cannot change a production frame and must not demand a
 * human screenshot review. Any mixed/ambiguous hunk remains UI-affecting.
 */
function rustTestModuleRanges(source) {
  const lines = source.split(/\r?\n/);
  const ranges = [];
  for (let i = 0; i < lines.length; i++) {
    if (lines[i].trim() !== "#[cfg(test)]") continue;
    let module = i + 1;
    while (module < lines.length &&
      (lines[module].trim() === "" || lines[module].trim().startsWith("#["))) module++;
    if (!/^\s*(?:(?:pub(?:\([^)]*\))?)\s+)?mod\s+[A-Za-z_]\w*\s*\{/.test(lines[module] || "")) continue;
    let end = module + 1;
    while (end < lines.length && !/^\}\s*(?:\/\/.*)?$/.test(lines[end])) end++;
    if (end < lines.length) {
      // git may attach the blank separator between adjacent test modules
      // to either insertion. It is safe only when it directly borders
      // a recognized test module; nonblank production lines stay covered.
      let start = i;
      let last = end;
      while (start > 0 && lines[start - 1].trim() === "") start--;
      while (last + 1 < lines.length && lines[last + 1].trim() === "") last++;
      ranges.push({ start: start + 1, end: last + 1 });
    }
  }
  return ranges;
}
function changedSpanIsTestOnly(ranges, start, count) {
  if (count === 0) return true;
  return ranges.some((range) =>
    start >= range.start && start + count - 1 <= range.end
  );
}
export function isRustTestOnlyDiff(before, after, diff) {
  const hunks = [...diff.matchAll(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/gm)];
  if (!hunks.length) return false;
  const oldRanges = rustTestModuleRanges(before);
  const newRanges = rustTestModuleRanges(after);
  return hunks.every((hunk) => {
    const oldCount = Number(hunk[2] ?? 1);
    const newCount = Number(hunk[4] ?? 1);
    return changedSpanIsTestOnly(oldRanges, Number(hunk[1]), oldCount) &&
      changedSpanIsTestOnly(newRanges, Number(hunk[3]), newCount);
  });
}
function nonEmpty(s) { return typeof s === "string" && s.trim().length > 0; }
function isSha(s) { return typeof s === "string" && /^[0-9a-f]{40}$/.test(s); }
function safeEvidencePath(s) {
  return typeof s === "string" &&
    /^docs\/ui-visual-verification\/evidence\/[a-zA-Z0-9/_-]+\.png$/.test(s) &&
    !s.split("/").includes("..");
}
const PNG_SIGNATURE = Buffer.from([137,80,78,71,13,10,26,10]);
const PNG_CRC_TABLE = Uint32Array.from({length: 256}, (_, n) => {
  for (let i = 0; i < 8; i++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1;
  return n >>> 0;
});
function pngCrc(bytes) {
  let crc = 0xffffffff;
  for (const b of bytes) crc = PNG_CRC_TABLE[(crc ^ b) & 255] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}
function paeth(a,b,c) {
  const p = a+b-c, pa = Math.abs(p-a), pb = Math.abs(p-b), pc = Math.abs(p-c);
  return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
}
/** Decode the lossless, opaque 8-bit RGB/RGBA subset used for full-window
 * screenshot evidence. Unsupported encodings must be losslessly converted,
 * never accepted just because their signature looks like PNG. */
function verifyScreenshot(bytes, width, height) {
  if (!Buffer.isBuffer(bytes) || !bytes.subarray(0,8).equals(PNG_SIGNATURE))
    throw Error("invalid PNG signature");
  let pos=8, channels=0, seenHeader=false, seenPalette=false, seenData=false,
      dataEnded=false, seenEnd=false;
  const data=[];
  while (pos < bytes.length) {
    if (bytes.length-pos < 12) throw Error("truncated PNG chunk");
    const size=bytes.readUInt32BE(pos), type=bytes.toString("ascii",pos+4,pos+8);
    const end=pos+12+size;
    if (end>bytes.length || !/^[A-Za-z]{2}[A-Z][A-Za-z]$/.test(type))
      throw Error("invalid PNG chunk");
    if (pngCrc(bytes.subarray(pos+4,end-4))!==bytes.readUInt32BE(end-4))
      throw Error("PNG CRC mismatch");
    const chunk=bytes.subarray(pos+8,end-4);
    if (!seenHeader && type!=="IHDR") throw Error("IHDR must be first");
    if (type==="IHDR") {
      if (seenHeader || size!==13) throw Error("invalid IHDR");
      seenHeader=true;
      const w=chunk.readUInt32BE(0),h=chunk.readUInt32BE(4);
      if (!w || !h || w!==width || h!==height)
        throw Error("PNG dimensions must match physical viewport");
      if (w*h>40_000_000) throw Error("PNG exceeds 40 million pixel evidence bound");
      if (chunk[8]!==8 || ![2,6].includes(chunk[9]) ||
          chunk[10]!==0 || chunk[11]!==0 || chunk[12]!==0)
        throw Error("PNG must be non-interlaced 8-bit RGB/RGBA");
      channels=chunk[9]===2?3:4;
    } else if (type==="PLTE") {
      if (seenPalette || seenData || !size || size%3 || size>768)
        throw Error("invalid PLTE");
      seenPalette=true;
    } else if (type==="IDAT") {
      if (dataEnded) throw Error("nonconsecutive IDAT chunks");
      seenData=true;
      data.push(chunk);
    } else if (type==="IEND") {
      if (!seenData || size || end!==bytes.length) throw Error("invalid IEND");
      seenEnd=true;
    } else {
      if (type==="tRNS") throw Error("transparent screenshot not permitted");
      if (/^[A-Z]/.test(type)) throw Error("unknown critical PNG chunk");
    }
    if (seenData && type!=="IDAT") dataEnded=true;
    pos=end;
    if (seenEnd) break;
  }
  if (!seenHeader || !seenData || !seenEnd) throw Error("incomplete PNG");
  const stride=width*channels, expected=(stride+1)*height;
  const compressed=Buffer.concat(data);
  let decoded;
  try {
    const result=inflateSync(compressed,{maxOutputLength:expected,info:true});
    if (result.engine.bytesWritten!==compressed.length)
      throw Error("trailing compressed data");
    decoded=result.buffer;
  } catch (e) { throw Error("PNG IDAT decode failed: "+e.message); }
  if (decoded.length!==expected) throw Error("PNG scanline length mismatch");
  let prev=Buffer.alloc(stride),row=Buffer.alloc(stride),offset=0;
  let first=null, different=false;
  for (let y=0;y<height;y++) {
    const filter=decoded[offset++];
    if (filter>4) throw Error("invalid PNG scanline filter");
    for (let x=0;x<stride;x++) {
      const a=x>=channels?row[x-channels]:0,b=prev[x],c=x>=channels?prev[x-channels]:0;
      const prediction=filter===0?0:filter===1?a:filter===2?b:filter===3?(a+b)>>>1:paeth(a,b,c);
      row[x]=(decoded[offset++]+prediction)&255;
    }
    for (let x=0;x<stride;x+=channels) {
      if (channels===4 && row[x+3]!==255) throw Error("transparent screenshot not permitted");
      const rgb=(row[x]<<16)|(row[x+1]<<8)|row[x+2];
      if (first===null) first=rgb;
      else if (rgb!==first) different=true;
    }
    [prev,row]=[row,prev];
  }
  if (!different) throw Error("uniform screenshot cannot be visual evidence");
  return createHash("sha256").update(bytes).digest("hex");
}
function validState(state) {
  return state && nonEmpty(state.screen) && nonEmpty(state.theme) &&
    nonEmpty(state.fixtureId);
}
/** Validates structural pixel evidence and metadata, not human visual quality. */
export function validateVisualAudit(audit, {
  fileExists = () => false,
  fileBytes = () => Buffer.alloc(0),
  blobSha = () => null,
  seenEvidence = new Map(),
} = {}) {
  const errors = [];
  const bad = (msg) => errors.push(msg);
  if (!audit || typeof audit !== "object" || Array.isArray(audit)) {
    return ["Audit must be an object"];
  }
  if (audit.schemaVersion !== 1) bad("schemaVersion must be 1");
  if (!nonEmpty(audit.id)) bad("id is required");
  if (!nonEmpty(audit.screen)) bad("screen is required");
  if (!Array.isArray(audit.files) || !audit.files.length ||
      audit.files.some((f) => !isUiSource(f) && !/^src\/.*\.(tsx|jsx|css|scss)$/.test(f)) ||
      new Set(audit.files).size !== audit.files.length) {
    bad("files must be unique UI source paths");
  }
  if (!["PASS", "FAIL", "NOT_VERIFIED"].includes(audit.visualStatus)) {
    bad("visualStatus must be PASS, FAIL or NOT_VERIFIED");
    return errors;
  }
  if (audit.visualStatus === "FAIL") {
    if (!Array.isArray(audit.defects) || !audit.defects.some(
      (d) => nonEmpty(d.id) && nonEmpty(d.description) && d.status === "OPEN"
    )) bad("FAIL requires a documented OPEN defect");
  }
  if (audit.visualStatus === "NOT_VERIFIED" && !nonEmpty(audit.reason)) {
    bad("NOT_VERIFIED requires a reason");
  }
  if (audit.visualStatus !== "PASS") return errors;

  if (!audit.review || !nonEmpty(audit.review.reviewer) ||
      !nonEmpty(audit.review.reviewedAt) ||
      audit.review.platform !== "Windows") {
    bad("PASS requires a named Windows reviewer and review date");
  }
  if (!Array.isArray(audit.defects) ||
      audit.defects.some((d) => d.status !== "CLOSED")) {
    bad("PASS requires a defects array with no unresolved defect");
  }
  for (const f of audit.files || []) {
    const sha = audit.sourceBlobs?.[f];
    if (!isSha(sha) || sha !== blobSha(f)) {
      bad("PASS screenshot must match the current Git blob of " + f);
    }
  }
  const cases = audit.review?.cases;
  if (!Array.isArray(cases) || cases.length < 2) {
    bad("PASS requires at least two distinct Windows viewport cases");
    return errors;
  }
  const widths = new Set();
  let fullHD=false;
  const seenPaths=new Set();
  for (const [i, item] of cases.entries()) {
    const prefix = "case " + (i + 1) + ": ";
    const width = item?.viewport?.width;
    const height = item?.viewport?.height;
    const scale = item?.viewport?.scalePercent;
    if (!Number.isInteger(width) || !Number.isInteger(height) ||
        width < 800 || height < 600 ||
        !Number.isInteger(scale) || scale < 100 || scale > 250) {
      bad(prefix + "viewport width, height and DPI scale are required");
    } else {
      widths.add(width);
      if (width>=1920 && height>=1080) fullHD=true;
      const lw=item.viewport.logicalWidth, lh=item.viewport.logicalHeight;
      if (!Number.isFinite(lw) || !Number.isFinite(lh) || lw<=0 || lh<=0 ||
          Math.round(lw*scale/100)!==width || Math.round(lh*scale/100)!==height)
        bad(prefix + "logical points, physical pixels and DPI scale disagree");
    }
    if (!validState(item?.startState) || !validState(item?.captureState) ||
        !Number.isInteger(item?.startState?.windowWidth) || item.startState.windowWidth<=0 ||
        !Number.isInteger(item?.startState?.windowHeight) || item.startState.windowHeight<=0) {
      bad(prefix + "start/capture state (screen, theme, fixture and initial window) required");
    } else if ((item.startState.theme!==item.captureState.theme ||
        item.startState.fixtureId!==item.captureState.fixtureId) && !nonEmpty(item.stateChangeReason)) {
      bad(prefix + "theme/fixture change requires a reason");
    }
    for (const name of REQUIRED_CHECKS) {
      if (item?.checks?.[name] !== true) bad(prefix + name + " is not PASS");
    }
    const screenshot = item?.screenshot;
    if (!safeEvidencePath(screenshot) || !fileExists(screenshot)) {
      bad(prefix + "sanitized in-repo PNG evidence is required");
    } else {
      if (seenPaths.has(screenshot)) bad(prefix + "duplicate screenshot path");
      seenPaths.add(screenshot);
      try {
        const hash=verifyScreenshot(fileBytes(screenshot),width,height);
        if (seenEvidence.has(hash)) bad(prefix + "duplicate screenshot content: " + seenEvidence.get(hash));
        else seenEvidence.set(hash,audit.id + " / " + (i+1));
      } catch (e) { bad(prefix + "screenshot invalid: " + e.message); }
    }
  }
  if (widths.size < 2 || ![...widths].some((w) => w <= 1500) ||
      !fullHD) {
    bad("PASS needs a 1920×1080px-or-larger and a 1500px-or-smaller viewport");
  }
  return errors;
}

/** Compare only changed UI sources, not the entire historical backlog. */
export function checkVisualChanges(changedPaths, readAudit, env = {}) {
  const changes = [...new Set(changedPaths.map((p) => p.replaceAll("\\", "/")))];
  const ui = changes.filter(isUiSource);
  const records = changes.filter(isAuditFile);
  const errors = [], results = [];
  if (ui.length && !records.length) {
    errors.push("UI source changed without a changed visual audit JSON");
  }
  const covered = new Set();
  const seenEvidence = new Map();
  for (const path of records) {
    let audit;
    try { audit = readAudit(path); }
    catch (e) { errors.push(path + ": cannot read audit: " + e.message); continue; }
    const problems = validateVisualAudit(audit, {...env,seenEvidence});
    errors.push(...problems.map((e) => path + ": " + e));
    if (audit?.visualStatus !== "PASS") {
      errors.push(path + ": visual status is " +
        String(audit?.visualStatus || "MISSING") + ", not PASS");
    }
    for (const f of audit?.files || []) covered.add(f);
    results.push({ path, status: audit?.visualStatus || "INVALID" });
  }
  for (const f of ui) {
    if (!covered.has(f)) errors.push("Missing updated visual audit coverage: " + f);
  }
  return { pass: errors.length === 0, ui, records: results, errors };
}
function git(...args) {
  return execFileSync("git", args, { encoding: "utf8", stdio: ["ignore","pipe","pipe"] }).trim();
}
function proofEnv() {
  const root = process.cwd();
  return {
    fileExists: (f) => existsSync(join(root, f)),
    fileBytes: (f) => readFileSync(join(root, f)),
    blobSha: (f) => {
      try { return git("hash-object", "--", f); } catch { return null; }
    },
  };
}
function auditFiles() {
  const dir = "docs/ui-visual-verification/audits";
  return readdirSync(dir).filter((f) => f.endsWith(".json")).map((f) => dir + "/" + f);
}
function main() {
  const arg = process.argv[2];
  let paths;
  if (arg === "--base" && process.argv[3]) {
    paths = git("diff", "--name-only", process.argv[3] + "...HEAD").split("\n").filter(Boolean);
  } else if (arg === "--all") {
    paths = auditFiles();
  } else if (arg === "--audit" && process.argv[3]) {
    paths = [process.argv[3]];
  } else {
    throw Error("Usage: node scripts/check-ui-visual-verification.mjs --base <git-sha> | --all | --audit <path>");
  }
  if (arg === "--base" && process.argv[3]) {
    const base = process.argv[3];
    paths = paths.filter((path) => {
      if (!isUiSource(path) || !path.endsWith(".rs")) return true;
      try {
        const diff = git("diff", "--unified=0", base + "...HEAD", "--", path);
        const before = git("show", base + ":" + path);
        const after = readFileSync(path, "utf8");
        return !isRustTestOnlyDiff(before, after, diff);
      } catch {
        // Fail closed: an unreadable or ambiguous diff is still a UI change.
        return true;
      }
    });
  }
  const result = checkVisualChanges(
    paths, (f) => JSON.parse(readFileSync(f, "utf8")), proofEnv()
  );
  const headline = result.pass ? "PASS: evidence gate met" :
    "BLOCKED: no visual approval (build status is independent)";
  const lines = [
    "## UI Visual Verification",
    "**" + headline + "**",
    "Changed UI files: " + result.ui.length + "; audit records: " + result.records.length,
    ...result.records.map((r) => "- " + r.path + ": " + r.status),
    ...result.errors.map((e) => "- BLOCKER: " + e),
    "",
    "A successful static check NEVER proves absence of clipping. Visual PASS requires human-reviewed screenshots.",
  ];
  console.log(lines.join("\n"));
  if (process.env.GITHUB_STEP_SUMMARY) {
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, lines.join("\n") + "\n");
  }
  if (!result.pass) process.exitCode = 1;
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { main(); } catch (error) {
    console.error("UI visual verification failed closed:", error.message);
    process.exitCode = 1;
  }
}
