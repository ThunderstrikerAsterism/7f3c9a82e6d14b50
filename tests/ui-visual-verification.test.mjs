import { deflateSync } from "node:zlib";
import test from "node:test";
import assert from "node:assert/strict";
import {
  REQUIRED_CHECKS, isUiSource, isRustTestOnlyDiff, validateVisualAudit, checkVisualChanges,
} from "../scripts/check-ui-visual-verification.mjs";

const source = "egui-app/src/manual_workspace.rs";
const auditPath = "docs/ui-visual-verification/audits/example.json";
const pngPath = "docs/ui-visual-verification/evidence/redacted.png";
const narrowPath = "docs/ui-visual-verification/evidence/narrow.png";
const alternatePath = "docs/ui-visual-verification/evidence/alternate.png";
const blob = "a".repeat(40);
const signature = Buffer.from([137,80,78,71,13,10,26,10]);
function chunk(type,data) {
  const h=Buffer.alloc(8), tail=Buffer.alloc(4); h.writeUInt32BE(data.length); h.write(type,4);
  let crc=0xffffffff;
  for(const b of Buffer.concat([h.subarray(4),data])){
    crc^=b;
    for(let i=0;i<8;i++) crc=(crc>>>1)^((crc&1)?0xedb88320:0);
  }
  tail.writeUInt32BE((crc^0xffffffff)>>>0);
  return Buffer.concat([h,data,tail]);
}
function makePng(w,h,{uniform=false,rgba=false,transparent=false,badFilter=false,brokenData=false,filters=false}={}) {
  const hdr=Buffer.alloc(13); hdr.writeUInt32BE(w,0); hdr.writeUInt32BE(h,4);
  hdr[8]=8; hdr[9]=rgba?6:2;
  const channels=rgba?4:3, stride=w*channels+1, raw=Buffer.alloc(stride*h);
  for(let y=0;y<h;y++){
    const start=y*stride;
    if (badFilter && y===0) raw[start]=5;
    for(let x=0;x<w;x++){
      const i=start+1+x*channels; raw[i]=uniform?20:x%256;
      raw[i+1]=uniform?20:y%256; raw[i+2]=20;
      if(rgba) raw[i+3]=transparent?0:255;
    }
  }
  let encoded=raw;
  if(filters){
    encoded=Buffer.from(raw);
    for(let y=0;y<h;y++){
      const f=y%5; encoded[y*stride]=f;
      for(let j=0;j<stride-1;j++){
        const i=y*stride+1+j;
        const a=j>=channels?raw[i-channels]:0,b=y?raw[i-stride]:0,c=y&&j>=channels?raw[i-stride-channels]:0;
        const distances=[Math.abs(b-c),Math.abs(a-c),Math.abs(a+b-2*c)];
        const predictor=[a,b,c][distances.indexOf(Math.min(...distances))];
        encoded[i]=(raw[i]-[0,a,b,Math.floor((a+b)/2),predictor][f]+256)%256;
      }
    }
  }
  const compressed=brokenData?Buffer.from("not deflate"):deflateSync(encoded);
  const half=Math.floor(compressed.length/2);
  return Buffer.concat([signature,chunk("IHDR",hdr),
    chunk("IDAT",compressed.subarray(0,half)),chunk("IDAT",compressed.subarray(half)),chunk("IEND",Buffer.alloc(0))]);
}
const png=makePng(1920,1080), narrow=makePng(1366,768,{rgba:true});
const headerOnly=Buffer.alloc(24);
signature.copy(headerOnly,0);headerOnly.write("IHDR",12,"ascii");

function passAudit() {
  const checks=Object.fromEntries(REQUIRED_CHECKS.map((key)=>[key,true]));
  const viewport=(width,height,scalePercent,screenshot)=>({
    viewport:{width,height,scalePercent,logicalWidth:width*100/scalePercent,logicalHeight:height*100/scalePercent},
    checks:{...checks},screenshot,
    startState:{screen:"initial",theme:"dark",fixtureId:"synthetic-only",windowWidth:width,windowHeight:height},
    captureState:{screen:"target",theme:"dark",fixtureId:"synthetic-only"},
  });
  return {
    schemaVersion:1,id:"example",screen:"manual classification",
    files:[source],visualStatus:"PASS",
    sourceBlobs:{[source]:blob},defects:[],
    review:{
      reviewer:"Windows QA",reviewedAt:"2026-11-24",platform:"Windows",
      cases:[viewport(1920,1080,100,pngPath),viewport(1366,768,125,narrowPath)],
    },
  };
}
const proof={
  fileExists:(f)=>[pngPath,narrowPath,alternatePath].includes(f),
  fileBytes:(f)=>f===narrowPath?narrow:png,
  blobSha:()=>blob,
};
const wideProof=(bytes)=>({...proof,fileBytes:(p)=>p===pngPath?bytes:proof.fileBytes(p)});
test("UI source recognition does not misclassify backend-only files",()=>{
  assert.equal(isUiSource(source),true);
  assert.equal(isUiSource("egui-app/src/theme.rs"),true);
  assert.equal(isUiSource("egui-app/src/settings_help.rs"),true);
  assert.equal(isUiSource("egui-app/src/cell_navigation.rs"),true);
  assert.equal(isUiSource("src/orders/ManualClassification.tsx"),false);
  assert.equal(isUiSource("src/styles/ui.css"),false);
  assert.equal(isUiSource("egui-app/src/gateway.rs"),false);
  assert.equal(isUiSource("crates/bando-data-access/src/lib.rs"),false);
});
test("reviewed storage and background modules are not visual renderers",()=>{
  const backend=["business_state.rs","excel_service.rs","order_history_memo.rs",
    "settings_store.rs","factory_reply_inbox.rs"].map(f=>"egui-app/src/"+f);
  for(const f of backend) assert.equal(isUiSource(f),false,f);
  assert.equal(checkVisualChanges(backend,()=>{throw Error("unreachable");},proof).pass,true);
  for(const f of ["egui-app/src/excel_manager.rs","egui-app/src/settings_view.rs",
    "egui-app/src/order_history_manager.rs","egui-app/src/main.rs",
    "egui-app/src/components.rs","egui-app/src/widgets/factory_reply_inbox.rs"]){
    assert.equal(isUiSource(f),true,f);
    assert.equal(checkVisualChanges([...backend,f],()=>{},proof).pass,false);
  }
});
test("a changed UI source without a changed evidence manifest blocks the gate",()=>{
  const result=checkVisualChanges([source],()=>{throw Error("unreachable");},proof);
  assert.equal(result.pass,false);
  assert.match(result.errors.join(" "),/without a changed visual audit/);
});
test("a changed manifest marked failed must not be reported as UI PASS",()=>{
  const fail={
    ...passAudit(),visualStatus:"FAIL",review:undefined,
    defects:[{id:"UI-84-CLIP",description:"운임 선택 버튼 하단 잘림",status:"OPEN"}],
  };
  assert.deepEqual(validateVisualAudit(fail,proof),[]);
  const result=checkVisualChanges([source,auditPath],()=>fail,proof);
  assert.equal(result.pass,false);
  assert.match(result.errors.join(" "),/not PASS/);
});
test("a PASS label without screenshot, reviewer, checks and matching file hash is rejected",()=>{
  const fake=passAudit();
  fake.review.cases[0].checks.footerVisible=false;
  fake.review.cases[1].screenshot="docs/private/unverified.png";
  fake.sourceBlobs[source]="b".repeat(40);
  const problems=validateVisualAudit(fake,proof).join(" ");
  assert.match(problems,/Git blob/);
  assert.match(problems,/footerVisible/);
  assert.match(problems,/in-repo PNG/);
});
test("synthetic two-viewport PNG fixtures and matching blobs pass evidence rules",()=>{
  const result=checkVisualChanges([source,auditPath],()=>passAudit(),proof);
  assert.deepEqual(result.errors,[]);
  assert.equal(result.pass,true);
});
test("fresh UI modifications require their own audit coverage",()=>{
  const extra="egui-app/src/components.rs";
  const result=checkVisualChanges([source,extra,auditPath],()=>passAudit(),proof);
  assert.equal(result.pass,false);
  assert.match(result.errors.join(" "),/components.rs/);
});
test("non-UI changes do not create artificial visual approvals",()=>{
  const result=checkVisualChanges(["docs/README.md"],()=>{},proof);
  assert.equal(result.pass,true);
  assert.deepEqual(result.records,[]);
});

test("Rust-only test module edits do not require visual screenshot review",()=>{
  const before=[
    "pub fn render() {}",
    "#[cfg(test)]",
    "mod tests {",
    "    #[test]",
    "    fn contract() {",
    "        assert!(true);",
    "    }",
    "}",
  ].join("\n");
  const after=before.replace("assert!(true)","assert!(false)");
  const diff="@@ -6 +6 @@\n-        assert!(true);\n+        assert!(false);";
  assert.equal(isRustTestOnlyDiff(before,after,diff),true);
});
test("mixed production and test changes remain subject to visual review",()=>{
  const before=[
    "pub fn render() {}",
    "#[cfg(test)]",
    "mod tests {",
    "    #[test]",
    "    fn contract() {",
    "        assert!(true);",
    "    }",
    "}",
  ].join("\n");
  const after=before.replace("render() {}","render() { /* layout changed */ }")
    .replace("assert!(true)","assert!(false)");
  const diff="@@ -1 +1 @@\n-pub fn render() {}\n+pub fn render() { /* layout changed */ }\n@@ -6 +6 @@\n-        assert!(true);\n+        assert!(false);";
  assert.equal(isRustTestOnlyDiff(before,after,diff),false);
});
test("a newly added cfg(test) module is recognized as test-only",()=>{
  const before="pub fn render() {}";
  const after=before+"\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn contract() {}\n}";
  const diff="@@ -1,0 +2,5 @@\n+#[cfg(test)]\n+mod tests {\n+    #[test]\n+    fn contract() {}\n+}";
  assert.equal(isRustTestOnlyDiff(before,after,diff),true);
});

test("retired React changes cannot block an egui-only operational visual gate",()=>{
  const old=["src/orders/ManualClassification.tsx","src/styles/developer.css"];
  assert.equal(checkVisualChanges(old,()=>{throw Error("unreachable");},proof).pass,true);
  const mixed=checkVisualChanges([...old,source],()=>{throw Error("unreachable");},proof);
  assert.equal(mixed.pass,false);
  assert.deepEqual(mixed.ui,[source]);
});


test("inserting a test module between adjacent modules includes its blank separator",()=>{
  const before="pub fn render() {}\n\n#[cfg(test)]\nmod old_tests {\n    #[test]\n    fn old() {}\n}\n";
  const added="#[cfg(test)]\nmod new_tests {\n    #[test]\n    fn new_test() {}\n}\n\n";
  const after=before.replace("#[cfg(test)]",added+"#[cfg(test)]");
  const diff="@@ -2,0 +3,6 @@\n"+added.trimEnd().split("\n").map(line=>"+"+line).join("\n")+"\n+";
  assert.equal(isRustTestOnlyDiff(before,after,diff),true);
  const mixed=after.replace("pub fn render() {}","pub fn render() { layout(); }");
  assert.equal(isRustTestOnlyDiff(before,mixed,
    "@@ -1 +1 @@\n-pub fn render() {}\n+pub fn render() { layout(); }\n"+diff),false);
});

test("reject fake PNG header and CRC/data corruption",()=>{
  assert.match(validateVisualAudit(passAudit(),wideProof(headerOnly)).join(" "),/PNG/);
  const changed=Buffer.from(png); changed[29]^=1;
  assert.match(validateVisualAudit(passAudit(),wideProof(changed)).join(" "),/CRC/);
  assert.match(validateVisualAudit(passAudit(),wideProof(makePng(1920,1080,{brokenData:true}))).join(" "),/IDAT decode/);
  assert.match(validateVisualAudit(passAudit(),wideProof(makePng(1920,1080,{badFilter:true}))).join(" "),/filter/);
});
test("reject mismatched and undersized physical viewport",()=>{
  const a=passAudit();a.review.cases[0].viewport.height=900;
  a.review.cases[0].viewport.logicalHeight=900;
  assert.match(validateVisualAudit(a,wideProof(makePng(1920,900))).join(" "),/1920×1080/);
  assert.match(validateVisualAudit(passAudit(),wideProof(makePng(1919,1080))).join(" "),/dimensions/);
});
test("reject identical path or content reused across cases",()=>{
  const a=passAudit();a.review.cases.push({...a.review.cases[0]});
  assert.match(validateVisualAudit(a,proof).join(" "),/duplicate screenshot path/);
  a.review.cases[2]={...a.review.cases[0],screenshot:alternatePath};
  assert.match(validateVisualAudit(a,proof).join(" "),/duplicate screenshot content/);
  const b=passAudit();b.id="other";
  const result=checkVisualChanges([auditPath,"docs/ui-visual-verification/audits/other.json"],p=>p===auditPath?passAudit():b,proof);
  assert.match(result.errors.join(" "),/duplicate screenshot content/);
});
test("reject blank and transparent screenshots",()=>{
  assert.match(validateVisualAudit(passAudit(),wideProof(makePng(1920,1080,{uniform:true}))).join(" "),/uniform/);
  assert.match(validateVisualAudit(passAudit(),wideProof(makePng(1920,1080,{rgba:true,transparent:true}))).join(" "),/transparent/);
});
test("logical DPI and capture/start state must be declared",()=>{
  const a=passAudit();a.review.cases[1].viewport.logicalWidth=1366;
  delete a.review.cases[0].startState;
  assert.match(validateVisualAudit(a,proof).join(" "),/logical points/);
  assert.match(validateVisualAudit(a,proof).join(" "),/start\/capture state/);
  const b=passAudit(); b.review.cases[0].captureState.theme="light";
  assert.match(validateVisualAudit(b,proof).join(" "),/requires a reason/);
  b.review.cases[0].stateChangeReason="review intended theme change";
  assert.deepEqual(validateVisualAudit(b,proof),[]);
});

test("valid PNG scanline filters 0 to 4 and split IDAT decode",()=>{
  assert.deepEqual(validateVisualAudit(passAudit(),wideProof(makePng(1920,1080,{filters:true}))),[]);
});
