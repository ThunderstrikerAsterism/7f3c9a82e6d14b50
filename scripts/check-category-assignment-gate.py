"""Fail CI when mandatory category validation or reviewed relational write ownership disappears.

Lexical source guard, not a Rust call-graph/type checker. Enforce the
unconditional first check at the authoritative writer and editor, reviewed
delegations, and reject new references to the reviewed low-level writers.
Existing bootstrap/migration call sites are count-limited; their internal
validation semantics are a separate audit.
"""
from collections import Counter
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tomllib

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
RUST = runpy.run_path(str(HERE / "check-egui-layout-placement.py"))
production = RUST["production"]
function_regions = RUST["function_regions"]
STORAGE = "crates/bando-data-access/src/storage.rs"
RELATIONAL = "crates/bando-data-access/src/relational_write.rs"
PRODUCT = "crates/bando-data-access/src/product_commands.rs"
CATALOG = "crates/bando-data-access/src/business_core/catalog_clients.rs"
CATEGORIES = "crates/bando-data-access/src/business_core/catalog_clients/categories.rs"
TAURI = "src-tauri/src/lib.rs"
# Match canonical exact call and propagated error, not comments or strings.
FIRST = {
    (STORAGE, "write_validated"): "crate::validate_category_transition(current,&state)?;",
    (CATALOG, "validate_product"): "bando_data_access::validate_product_assignment(state,product)?;",
}
REQUIRED = {
    (STORAGE, "write_v2_snapshot"): ["write_validated(&tx,&current,state,expected_revision,validate_orders,false)?"],
    (STORAGE, "finish_validated_update"): ["write_validated(tx,&current,state,expected_revision,validate_orders,prefer_workflow_patch)?"],
    (STORAGE, "write_validated"): ["crate::relational_write::store_v2_relational_delta(tx,current,&state)?"],
    (CATALOG, "apply_product_workbook"): ["bando_data_access::validate_category_transition(state,&next)?;"],
    (CATEGORIES, "validate"): ["bando_data_access::validate_category_transition(before,next)?;",
        "bando_data_access::validate_catalog_bootstrap(next)?;"],
    (CATEGORIES, "legacy_add"): ["validate(Some(input),&next)?;"],
    (TAURI, "write_snapshot"): ["bando_data_access::write_v2_snapshot(conn,state,expected_revision,validate_orders)",
        "bando_data_access::validate_category_transition(&current,&state)?;"],
    (PRODUCT, "patch_product_v2"): ["crate::storage::update_v2_reviewed_workbook(conn,mutate)",
        "crate::storage::update_v2_category_change(conn,mutate)",
        "crate::storage::update_v2_entity_if_changed(conn,true,mutate)"],
    (RELATIONAL, "store_v2_relational_delta"): ["store_relational(tx,state,Some(before),None)"],
    (RELATIONAL, "store_v2_relational"): ["store_relational(tx,state,None,None)"],
    (RELATIONAL, "store_single_order_delta"): ["store_relational(tx,state,Some(before),Some(position))"],
    ("crates/bando-data-access/src/lib.rs","legacy_migrate_relational"): ["super::recovery::migrate(conn)"],
    ("src-tauri/src/relational_store.rs","migrate"): ["bando_data_access::legacy_host_recovery::legacy_migrate_relational(conn)"],
    ("src-tauri/src/relational_store.rs","active"): ["bando_data_access::legacy_host_recovery::active(conn)"],
    ("src-tauri/src/relational_store.rs","hydrate"): ["bando_data_access::legacy_host_recovery::hydrate(conn,state)"],
    ("src-tauri/src/relational_store.rs","verify"): ["bando_data_access::legacy_host_recovery::verify(conn)"],
    ("src-tauri/src/product_name_enrichment.rs","apply_to_state"): ["bando_data_access::legacy_host_recovery::enrich_product_names(state)"],
}
# Include the bootstrap full-sync API and its private shared implementation.
# Existing migration entry points are allowed, not their use by new screens.
NARROW = re.compile(r"\b(?:store_v2_relational_delta|store_single_order_delta|store_v2_relational|store_relational|legacy_migrate_relational|legacy_host_recovery)\b|\brelational_store\s*::\s*store\b")
ALLOWED = {
    (RELATIONAL,"store_v2_relational_delta","store_v2_relational_delta"): 1,
    (RELATIONAL,"store_single_order_delta","store_single_order_delta"): 1,
    (STORAGE,"write_validated","store_v2_relational_delta"): 1,
    (STORAGE,"finish_stable_freight","store_single_order_delta"): 1,
    (RELATIONAL,"store_v2_relational","store_v2_relational"): 1,
    (RELATIONAL,"store_v2_relational","store_relational"): 1,
    (RELATIONAL,"store_v2_relational_delta","store_relational"): 1,
    (RELATIONAL,"store_single_order_delta","store_relational"): 1,
    (RELATIONAL,"store_relational","store_relational"): 1,
    ("crates/bando-data-access/src/lib.rs",None,"store_v2_relational"): 1,
    ("crates/bando-data-access/src/recovery.rs","migrate","store_v2_relational"): 1,
    ("src-tauri/src/relational_store.rs","store","store_v2_relational"): 1,
    ("crates/bando-data-access/src/lib.rs","legacy_migrate_relational","legacy_migrate_relational"): 1,
    ("src-tauri/src/relational_store.rs","migrate","legacy_migrate_relational"): 1,
    ("crates/bando-data-access/src/lib.rs",None,"legacy_host_recovery"): 1,
    ("src-tauri/src/relational_store.rs","active","legacy_host_recovery"): 1,
    ("src-tauri/src/relational_store.rs","hydrate","legacy_host_recovery"): 1,
    ("src-tauri/src/relational_store.rs","migrate","legacy_host_recovery"): 1,
    ("src-tauri/src/relational_store.rs","verify","legacy_host_recovery"): 1,
    ("src-tauri/src/product_name_enrichment.rs","apply_to_state","legacy_host_recovery"): 1,
    ("egui-app/src/test_workspace_init.rs","initialize_from_seed","store_v2_relational"): 1,
    (TAURI,"write_snapshot","relational_store::store"): 1,
}

def compact(source):
    return re.sub(r"\s+", "", source)

def body_for(code, name):
    regions = list(function_regions(code,{name}))
    if len(regions) != 1:
        return None
    _, _, start, end = regions[0]
    return compact(code[start:end])

def check_contract(path, source):
    code = production(source)
    findings = []
    for (owner, fn), required in FIRST.items():
        if owner != path:
            continue
        body = body_for(code,fn)
        if body is None or not body.startswith(required):
            findings.append(f"{fn}: must begin with {required}")
    for (owner, fn), calls in REQUIRED.items():
        if owner != path:
            continue
        body = body_for(code,fn)
        for call in calls:
            if body is None or body.count(call)!=1:
                findings.append(f"{fn}: missing or repeated required delegation {call}")
    if path=="egui-app/src/test_workspace_init.rs":
        # Only the isolated, exclusive-create bootstrap is a reviewed full
        # writer. New product assignments must pass the authoritative validator.
        body=body_for(code,"initialize_from_seed") or ""
        check="bando_data_access::validate_catalog_bootstrap(&state)?;"
        write="bando_data_access::store_v2_relational(&tx,&state)?;"
        if check+write not in body:
            findings.append("initialize_from_seed: full seed write requires immediately preceding category validation")
    if path==RELATIONAL:
        # Verify the equality of the category collection as well as the
        # product collection in the order-only boundary. Match in the
        # original function source using offsets from the masked source.
        regions=list(function_regions(code,{"store_single_order_delta"}))
        if len(regions)!=1:
            findings.append("store_single_order_delta: missing scope guard")
        else:
            _,_,start,end=regions[0]
            body=compact(source[start:end])
            for field in ("products","categories"):
                if f'before["{field}"]!=state["{field}"]' not in body:
                    findings.append(f"store_single_order_delta: missing {field} equality guard")
    return findings

def ownership(path, source):
    code=production(source)
    regions=list(function_regions(code,{fn for owner,fn,_ in ALLOWED if owner==path and fn is not None}))
    counts=Counter()
    failures=[]
    for match in NARROW.finditer(code):
        fn=next((name for name,start,_,end in regions if start<=match.start()<end),None)
        token=compact(match.group())
        key=(path,fn,token)
        if key==("crates/bando-data-access/src/lib.rs",None,"store_v2_relational"):
            # Permit only the existing public re-export, never a module-level alias.
            line=code[code.rfind("\n",0,match.start())+1:code.find("\n",match.end()) if code.find("\n",match.end())!=-1 else len(code)]
            if compact(line)!="pubuserelational_write::store_v2_relational;":
                failures.append(f"{code.count(chr(10),0,match.start())+1}: unauthorized full-sync re-export")
                continue
        if key==("crates/bando-data-access/src/lib.rs",None,"legacy_host_recovery"):
            start=code.rfind("\n",0,match.start())+1
            end=code.find("\n",match.end())
            line=code[start:end if end!=-1 else len(code)]
            # Match the actual declaration's immediately preceding attributes.
            if compact(line)!="pubmodlegacy_host_recovery{" or not re.search(
                r'(?m)^\s*#\[cfg\(feature\s*=\s*"legacy-tauri-recovery"\)\]\s*\n\s*#\[doc\(hidden\)\]\s*\n\s*\Z',
                source[:start]):
                failures.append("legacy compatibility module must retain its exact feature gate")
                continue
        counts[key]+=1
        if counts[key]>ALLOWED.get(key,0):
            line=code.count("\n",0,match.start())+1
            failures.append(f"{line}: {match.group()} outside reviewed storage owner")
    return failures

FEATURE="legacy-tauri-recovery"
FEATURE_OWNER="crates/bando-data-access/Cargo.toml"
FEATURE_CONSUMER="src-tauri/Cargo.toml"
FEATURE_USES={
    (FEATURE_OWNER,("features",FEATURE),"definition"),
    (FEATURE_CONSUMER,("dependencies","bando-data-access","features",0),"reference"),
}

def manifest_feature_uses(path, text):
    """Parse real TOML features/dependency feature lists, ignoring comments/metadata."""
    data=tomllib.loads(text)
    found=set()
    def references(value, where):
        if isinstance(value,str) and (value==FEATURE or value.endswith("/"+FEATURE)):
            found.add((path,where,"reference"))
        elif isinstance(value,list):
            for i,item in enumerate(value): references(item,where+(i,))
    def visit(node, where=()):
        if not isinstance(node,dict): return
        for key,value in node.items():
            here=where+(key,)
            if key=="features":
                if isinstance(value,dict):
                    if FEATURE in value:found.add((path,here+(FEATURE,),"definition"))
                    for name,items in value.items():references(items,here+(name,))
                elif isinstance(value,list):
                    references(value,here)
            elif isinstance(value,dict) and not (not where and key=="package") and not (where==("workspace",) and key=="metadata"):
                visit(value,here)
    visit(data)
    return found

LAUNCH_SCRIPT_SUFFIXES = frozenset((".py",".ps1",".sh",".cmd",".bat",".js",".mjs",".cjs",".ts"))
LAUNCH_DIR_PREFIXES = ("scripts/","tools/","packaging/","egui-app/packaging/")
LAUNCH_RECIPE_NAMES = frozenset(("makefile","justfile","taskfile","taskfile.yml","taskfile.yaml"))
COMPATIBILITY_SCANNER = "scripts/check-category-assignment-gate.py"

def compatibility_invocation_surface(path):
    # Git tracked paths are slash-separated. Do not treat docs, arbitrary
    # application source trees or similarly named scanners as launch paths.
    if path == COMPATIBILITY_SCANNER:
        return False
    file=Path(path)
    suffix=file.suffix.lower()
    launch_dir=path.startswith(LAUNCH_DIR_PREFIXES)
    root_file=file.parent==Path(".")
    recipe=file.name.lower() in LAUNCH_RECIPE_NAMES
    return ((path.startswith((".github/workflows/",".github/actions/"))
             and suffix in LAUNCH_SCRIPT_SUFFIXES | {".yml",".yaml"})
            or re.search(r"(^|/)\.cargo/config(?:\.toml)?$",path) is not None
            or ((launch_dir or root_file)
                and (suffix in LAUNCH_SCRIPT_SUFFIXES if launch_dir else suffix in (".cmd",".bat",".ps1",".sh",".py",".js",".mjs",".cjs")))
            or ((launch_dir or root_file) and recipe)
            or file.name=="package.json")

def compatibility_comment(path,line):
    suffix=Path(path).suffix.lower()
    stripped=line.lstrip()
    if suffix in (".cmd",".bat"):
        # CMD has no # or // comments. Do not suppress compound/escaped
        # commands or control delimiters. Only a narrow ordinary REM >nul
        # form (no shell metacharacters in the comment) is recognized.
        if re.match(r"^@?rem(?:\s|$)",stripped,re.I):
            rest=re.sub(r"\s+(?:[12]?)>\s*nul\s*$","",stripped,flags=re.I)
            return not re.search(r"[&|<>()^%!?]",rest)
        if stripped.startswith("::"):
            return not re.search(r"[&|<>()^%!?]",stripped)
        return False
    if suffix in (".sh",".ps1",".py",".yaml",".yml",".toml") or re.search(r"(^|/)\.cargo/config$",path):
        return stripped.startswith("#")
    if suffix in (".js",".mjs",".cjs",".ts"):
        return stripped.startswith("//")
    if Path(path).name.lower() in LAUNCH_RECIPE_NAMES:
        return stripped.startswith("#")
    return False

def compatibility_literal_lines(path,text):
    """Physical lines + continuation candidates; intentionally not a shell parser."""
    suffix=Path(path).suffix.lower()
    markers={".cmd":"^",".bat":"^",".ps1":"`",".sh":"\\",
             ".yaml":"^`\\",".yml":"^`\\"}.get(suffix,"")
    if Path(path).name.lower() in ("makefile","justfile","taskfile"):
        markers=chr(92)
    lines=text.splitlines()
    def continued(line):
        if not line or line[-1] not in markers:return False
        marker=line[-1]
        return (len(line)-len(line.rstrip(marker)))%2==1
    for i,line in enumerate(lines):
        if compatibility_comment(path,line):continue
        yield i+1,line
        j=i
        # Physical lines stay visible; one join per continuation chain.
        if i>0 and continued(lines[i-1]) and not compatibility_comment(path,lines[i-1]):
            continue
        parts=[]
        segment=line
        while continued(segment) and j+1<len(lines):
            parts.append(segment[:-1])
            j+=1
            segment=lines[j]
            if suffix in (".yaml",".yml"):
                # YAML literal block base indentation is stripped by runner.
                # Conservative candidate only; not a YAML evaluator.
                segment=segment.lstrip()
        if parts:yield i+1,"".join(parts+[segment])

def compatibility_invocation_findings(path,text):
    # Literal invocation/config scan, not shell/YAML data-flow analysis.
    # Dynamically supplied external command flags are outside this guard.
    findings=[]
    seen=set()
    for num,line in compatibility_literal_lines(path,text):
        if num in seen:continue
        if re.search(r"(?<![\w-])legacy-tauri-recovery(?![\w-])|(?<![\w-])--all-features(?![\w-])",line):
            seen.add(num)
            findings.append(f"{path}:{num}: unreviewed compatibility feature invocation")
    return findings

def self_test():
    good="fn write_validated(){crate::validate_category_transition(current,&state)?;}"
    assert not [x for x in check_contract(STORAGE,good) if "must begin" in x]
    for bad in [
        'fn write_validated(){}',
        'fn write_validated(){/* crate::validate_category_transition(current,&state)?; */}',
        'fn write_validated(){let text="crate::validate_category_transition(current,&state)?;";}',
        'fn write_validated(){if false {crate::validate_category_transition(current,&state)?;}}',
        'fn write_validated(){let _=crate::validate_category_transition(current,&state);}',
        'fn write_validated(){crate::validate_category_transition(&state,current)?;}',
    ]:
        assert any("must begin" in x for x in check_contract(STORAGE,bad)),bad
    assert ownership("egui-app/src/new.rs","fn write(){store_v2_relational_delta(tx,before,next);}")
    assert ownership("egui-app/src/new.rs","use crate::storage::store_single_order_delta as raw;")
    assert not ownership("new.rs","#[cfg(test)] mod tests {fn t(){store_single_order_delta();}}")
    assert ownership("new.rs","#[cfg(test)] mod tests {} fn write(){store_single_order_delta();}")
    assert not ownership(STORAGE,"fn write_validated(){store_v2_relational_delta();}")
    assert ownership(STORAGE,"fn write_validated(){store_v2_relational_delta();store_v2_relational_delta();}")
    assert ownership(STORAGE,"fn new_write(){store_v2_relational_delta();}")
    assert ownership("egui-app/src/new.rs","fn write(){bando_data_access::store_v2_relational(tx,state);}")
    assert ownership("egui-app/src/new.rs","use bando_data_access::store_v2_relational as raw;")
    assert ownership("src-tauri/src/new.rs","fn write(){relational_store :: store(tx,state);}")
    assert ownership("egui-app/src/new.rs","fn write(){bando_data_access::legacy_host_recovery::legacy_migrate_relational(conn);}")
    assert ownership("egui-app/src/new.rs","use bando_data_access::legacy_host_recovery::legacy_migrate_relational as raw;")
    for source in [
        "fn f(){bando_data_access::legacy_host_recovery::hydrate(c,s);}",
        "use bando_data_access::legacy_host_recovery as r;",
        "use bando_data_access::legacy_host_recovery::*;",
        "use bando_data_access::{legacy_host_recovery::{verify as r}};",
    ]:assert ownership("egui-app/src/new.rs",source),source
    legacy="src-tauri/src/relational_store.rs"
    assert not ownership(legacy,"fn hydrate(){bando_data_access::legacy_host_recovery::hydrate(conn,state);}")
    assert ownership(legacy,"fn hydrate(){bando_data_access::legacy_host_recovery::hydrate(conn,state);bando_data_access::legacy_host_recovery::hydrate(conn,state);}")
    module_owner="crates/bando-data-access/src/lib.rs"
    gated='# [cfg(feature = "legacy-tauri-recovery")]\n#[doc(hidden)]\npub mod legacy_host_recovery {\n}'
    # The actual reviewed declaration has the exact attribute spelling.
    gated=gated.replace("# [","#[")
    assert not ownership(module_owner,gated)
    assert ownership(module_owner,"pub mod legacy_host_recovery {\n}")
    assert ownership(module_owner,gated.replace("legacy-tauri-recovery","unrelated"))
    assert ownership(module_owner,gated.replace("pub mod legacy_host_recovery","pub mod other")+"\npub mod legacy_host_recovery {\n}")
    assert check_contract(legacy,"fn hydrate(){bando_data_access::legacy_host_recovery::verify(conn);}")
    assert not manifest_feature_uses("egui-app/Cargo.toml",'# legacy-tauri-recovery\n[package]\nname="native"\ndescription="legacy-tauri-recovery"')
    for manifest in [
        '[dependencies]\nrenamed={package="bando-data-access",features=["legacy-tauri-recovery"]}',
        '[features]\nfoo=["bando-data-access/legacy-tauri-recovery"]',
        '[features]\ndefault=["access?/legacy-tauri-recovery"]',
        '[target."cfg(windows)".dev-dependencies]\naccess={package="bando-data-access",features=["legacy-tauri-recovery"]}',
        '[workspace.dependencies]\naccess={package="bando-data-access",features=["legacy-tauri-recovery"]}',
        '[dependencies.package]\npackage="bando-data-access"\nfeatures=["legacy-tauri-recovery"]',
        '[dependencies.metadata]\npackage="bando-data-access"\nfeatures=["legacy-tauri-recovery"]',
    ]:assert manifest_feature_uses("egui-app/Cargo.toml",manifest),manifest
    assert manifest_feature_uses(FEATURE_OWNER,'[features]\nlegacy-tauri-recovery=[]')=={(FEATURE_OWNER,("features",FEATURE),"definition")}
    assert manifest_feature_uses(FEATURE_CONSUMER,'[dependencies]\nbando-data-access={features=["legacy-tauri-recovery"]}')=={(FEATURE_CONSUMER,("dependencies","bando-data-access","features",0),"reference")}
    assert not compatibility_invocation_findings(".github/workflows/a.yml","# cargo test --all-features\nrun: cargo test")
    for cmd in ['run: cargo test --features bando-data-access/legacy-tauri-recovery',
                'run: cargo check --all-features',
                'alias = ["test", "-F", "legacy-tauri-recovery"]',
                'RUSTFLAGS="--cfg feature=legacy-tauri-recovery"']:
        assert compatibility_invocation_findings(".cargo/config.toml",cmd),cmd
    for root_file in ("DEV_WINDOWS_EGUI.cmd","PACKAGE_WINDOWS_EGUI.cmd","SETUP_OCR_WINDOWS.cmd","launch.BAT","launch.PS1","launch.sh"):
        assert compatibility_invocation_surface(root_file),root_file
        assert compatibility_invocation_findings(root_file,"cargo test --all-features"),root_file
        assert compatibility_invocation_findings(root_file,"cargo test -F bando-data-access/legacy-tauri-recovery"),root_file
    for old_surface in (".cargo/config",".cargo/config.toml","egui-app/.cargo/config.toml",
                        ".github/workflows/test.yml",".github/actions/native.js","package.json","scripts/x.py"):
        assert compatibility_invocation_surface(old_surface),old_surface
    for launcher in ("launch.py","launch.js","launch.mjs","launch.cjs","tools/build.py",
                     "packaging/launch.cjs","egui-app/packaging/build.ps1","scripts/runner.mjs",
                     ".github/actions/runner.cjs","Makefile","justfile","Taskfile.yml",
                     "tools/Makefile","packaging/Taskfile"):
        assert compatibility_invocation_surface(launcher),launcher
        assert compatibility_invocation_findings(launcher,"cargo check --all-features"),launcher
    for excluded in (COMPATIBILITY_SCANNER,"docs/build.py","examples/launch.js",
                     "egui-app/src/helper.py","scripts/notes.md","docs/Makefile"):
        assert not compatibility_invocation_surface(excluded),excluded
    assert compatibility_invocation_surface("tools/check-category-assignment-gate.py")
    assert compatibility_invocation_surface("scripts/check-category-assignment-gate-copy.py")
    for path,comment in (("launch.mjs","//"),("scripts/run.cjs","//"),("tools/run.py","#"),
                         ("Makefile","#"),("justfile","#"),("Taskfile.yml","#")):
        assert not compatibility_invocation_findings(path,comment+" note --all-features"),path
    for path in ("Makefile","justfile"):
        assert compatibility_invocation_findings(path,"cargo check --all-"+chr(92)+chr(10)+"features"),path
    assert not compatibility_invocation_surface("docs/README.md")
    assert not compatibility_invocation_findings("BUILD.cmd","@REM documented --all-features")
    for path,marker in (("launch.cmd","^"),("launch.PS1",chr(96)),("launch.sh",chr(92)),(".github/workflows/x.yml",chr(92))):
        for left,right in (("--all-","features"),("legacy-tauri-","recovery")):
            assert compatibility_invocation_findings(path,"cargo test "+left+marker+chr(10)+right),path
    assert compatibility_invocation_findings("launch.cmd","# note & cargo test --all-features")
    assert not compatibility_invocation_findings("launch.cmd",":: note --all-features")
    assert not compatibility_invocation_findings("launch.cmd","REM --all-features > nul")
    assert compatibility_invocation_findings("launch.cmd",":: note & cargo test --all-features")
    assert compatibility_invocation_findings("launch.cmd","REM note ) & cargo test --all-features")
    assert compatibility_invocation_findings("launch.cmd","REM note > nul & cargo test --all-features")
    assert compatibility_invocation_findings("launch.sh","# note "+chr(92)+chr(10)+"cargo test --all-features")

    assert compatibility_invocation_findings("BUILD.cmd","REM note & cargo test --all-features")
    assert not compatibility_invocation_findings("PACKAGE_WINDOWS_EGUI.cmd","cargo run --manifest-path egui-app/packaging/Cargo.toml --bin asterism-packager -- %*")
    assert ownership("src-tauri/src/relational_store.rs","fn migrate(){legacy_migrate_relational(conn); legacy_migrate_relational(conn);}")
    assert not ownership("crates/bando-data-access/src/recovery.rs","fn migrate(){crate::store_v2_relational(tx,state)?;}")
    assert not ownership("crates/bando-data-access/src/lib.rs","pub use relational_write::store_v2_relational;")
    bootstrap="egui-app/src/test_workspace_init.rs"
    assert not ownership(bootstrap,"fn initialize_from_seed(){bando_data_access::store_v2_relational(&tx,&state)?;}")
    assert check_contract(bootstrap,"fn initialize_from_seed(){bando_data_access::store_v2_relational(&tx,&state)?;}")
    assert ownership(bootstrap,"fn other(){bando_data_access::store_v2_relational(&tx,&state)?;}")

def main():
    self_test()
    # The compatibility facade must be unavailable to ordinary native builds.
    manifests=subprocess.check_output(["git","ls-files","-z","--","*Cargo.toml"],cwd=REPO).decode("utf-8").split("\0")
    seen=set()
    for manifest in filter(None,manifests):
        content=(REPO/manifest).read_text(encoding="utf-8-sig")
        seen.update(manifest_feature_uses(manifest,content))
    if seen!=FEATURE_USES:
        print(f"legacy compatibility feature enabled or missing outside reviewed owners: {seen ^ FEATURE_USES}")
        return 1
    core=tomllib.loads((REPO/FEATURE_OWNER).read_text(encoding="utf-8-sig"))
    if core["features"][FEATURE]!=[]:
        print("legacy compatibility feature must remain an empty opt-in")
        return 1
    tracked=subprocess.check_output(["git","ls-files","-z"],cwd=REPO).decode("utf-8").split("\0")
    invocation=[]
    for path in filter(None,tracked):
        if compatibility_invocation_surface(path):
            invocation.extend(compatibility_invocation_findings(path,(REPO/path).read_text(encoding="utf-8-sig")))
    if invocation:
        print("\n".join(invocation),file=sys.stderr)
        return 1
    paths=subprocess.check_output(["git","ls-files","-z","--","*.rs"],cwd=REPO).decode("utf-8").split("\0")
    required={p for p,_ in FIRST}|{p for p,_ in REQUIRED}|{RELATIONAL}
    checked=set()
    failures=[]
    count=0
    for path in sorted(p for p in paths if p):
        source=(REPO/path).read_text(encoding="utf-8-sig")
        # The existing source guard masks inline test modules. Out-of-line
        # fixture files are omitted; they are not runtime save entry points.
        if re.match(r"\s*#!\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]",RUST["strip_literals"](source)):
            continue
        count+=1
        checked.add(path)
        failures.extend(f"{path}: {msg}" for msg in check_contract(path,source))
        failures.extend(f"{path}:{msg}" for msg in ownership(path,source))
    failures.extend(f"{path}: missing required owner" for path in sorted(required-checked))
    for error in failures:
        print(error,file=sys.stderr)
    print(f"category assignment save contract: {count} Rust files, {len(failures)} violation(s)")
    return int(bool(failures))

if __name__=="__main__":
    sys.exit(main())
