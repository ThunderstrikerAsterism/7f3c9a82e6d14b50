"""Check the current egui production bin with scoped Clippy and content-addressed inputs."""
from __future__ import annotations
import argparse, hashlib, json, os, pathlib, re, shutil, subprocess, sys, time
import sys
sys.dont_write_bytecode = True
import egui_ui_guard_policy as guard
import egui_ui_guard_scope as scope
P=pathlib.Path
RECEIPT='asterism_guard_receipt'
def run(argv,*,cwd,env,check=True,**kw):
    return subprocess.run(argv,cwd=cwd,env=env,check=check,**kw)
def exact_tools(cwd,env):
    rustup=shutil.which('rustup',path=env.get('PATH'))
    if not rustup: raise ValueError('rustup unavailable')
    tools={}
    for name in ('cargo','rustc','cargo-clippy','clippy-driver'):
        cp=run([rustup,'which',name],cwd=cwd,env=env,capture_output=True,text=True)
        p=P(cp.stdout.strip()).resolve(strict=True)
        guard.no_links(p)
        tools[name]=p
    if len({p.parent for p in tools.values()})!=1:raise ValueError('different Rust toolchain dirs')
    env['PATH']=str(tools['cargo'].parent)+os.pathsep+env.get('PATH','')
    versions={}
    for name in ('cargo','rustc','cargo-clippy','clippy-driver'):
        versions[name]=run([str(tools[name]),'--version'],cwd=cwd,env=env,capture_output=True,text=True).stdout.strip()
    host=run([str(tools['rustc']),'--version','--verbose'],cwd=cwd,env=env,capture_output=True,text=True).stdout
    if 'host: x86_64-pc-windows-msvc' not in host.splitlines():raise ValueError('expected Windows MSVC x64 Rust host')
    versions['rustc']=host.strip()
    return tools,versions
def prep_env(cwd):
    env=dict(os.environ)
    for raw in env:
        if guard.reserved_env(raw.upper()):raise ValueError('reserved environment: '+raw.upper())
    entries={}
    for raw,value in env.items():
        k=raw.upper()
        if k in guard.CONTROLLED_LOCATION:
            if k in entries:raise ValueError('duplicate controlled environment '+k)
            entries[k]=value
    home=P(entries.get('HOME') or entries.get('USERPROFILE') or str(P.home())).resolve(strict=True)
    cargo_home=P(entries.get('CARGO_HOME') or str(home/'.cargo')).resolve(strict=True)
    for k,p in (('HOME',home),('CARGO_HOME',cargo_home)):
        for raw in tuple(env):
            if raw.upper()==k:del env[raw]
        env[k]=str(p)
    locations={'HOME':str(home),'CARGO_HOME':str(cargo_home)}
    if 'USERPROFILE' in entries:
        up=P(entries['USERPROFILE']).resolve(strict=True);guard.no_links(up)
        locations['USERPROFILE']=entries['USERPROFILE']
    return env,home,cargo_home,locations
def canonical_path(p):
    guard.no_links(p)
    p=p.resolve(strict=True)
    s=str(p)
    if os.name=='nt' and s.startswith('\\\\?\\') and len(s)>=7 and s[5]==':':
        # Windows rustc/Clippy dep-info may record the same local file as a verbatim drive path.
        p=P(s[4:]).resolve(strict=True)
    return p
def local_file(root,p):
    p=canonical_path(p); guard.no_links(p)
    if not p.is_relative_to(root):raise ValueError('local input escapes project')
    if not p.is_file():raise ValueError('not a file')
    return p
def inputs(root,dep_extra):
    fs=scope.check_fs(root)
    paths={local_file(root,root/name) for name in fs}
    for name in ('egui-app/Cargo.toml','egui-app/Cargo.lock','egui-app/build.rs',
        'crates/bando-data-access/Cargo.toml','crates/asterism-license-server/Cargo.toml',
        'src-tauri/Cargo.toml','src-tauri/Cargo.lock','src-tauri/build.rs',
        'egui-app/clippy.toml','scripts/check-egui-ui-api-guard.py','scripts/test-egui-ui-api-guard.py','scripts/egui_ui_guard_policy.py','scripts/egui_ui_guard_scope.py','scripts/egui-ui-api-approved-paths.json','egui-app/build_support/brand_icons.rs','egui-app/assets/branding/Asterism-Mark.svg'):
        p=root/name
        if p.exists():paths.add(local_file(root,p))
    # Known local non-Rust compile inputs from the current production dep-info.
    for name in ('egui-app/resources/holidays.json','crates/bando-data-access/resources/state-seed.json',
      'src-tauri/resources/ocr/recognize.py','egui-app/src/test_workspace_schema.sql',
      'src-tauri/tauri.conf.json','src/tauri-product-images.json',
      'egui-app/assets/branding/Asterism-Wordmark.svg'):
        p=root/name
        if p.is_file():paths.add(local_file(root,p))
    paths.update(local_file(root,p) for p in dep_extra)
    return paths,fs
def receipt(root,paths,config_texts,env,tools,versions):
    h=hashlib.sha256()
    def add(label,data):
        label=label.encode('utf-8');h.update(len(label).to_bytes(8,'big'));h.update(label);h.update(len(data).to_bytes(8,'big'));h.update(data)
    for p in sorted(paths,key=lambda p:p.relative_to(root).as_posix().casefold()):
        add(p.relative_to(root).as_posix(),p.read_bytes())
    for key,value in sorted(config_texts.items()):add('config:'+key,value.encode('utf-8'))
    # Compile inputs only, never print values. Explicit absent marker.
    names=('ASTERISM_LICENSE_DEV','ASTERISM_LICENSE_ENDPOINT','ASTERISM_LICENSE_PUBLIC_KEY','ASTERISM_LICENSE_REQUIRED',
           'GITHUB_SHA','RUSTUP_TOOLCHAIN','CARGO_INCREMENTAL','CARGO_PROFILE_DEV_OPT_LEVEL','CARGO_PROFILE_DEV_DEBUG',
           'CARGO_BUILD_TARGET','CARGO_TARGET_DIR','CARGO_NET_OFFLINE')
    for key in names:add('env:'+key, b'\x01'+env[key].encode('utf-8') if key in env else b'\x00')
    for key,val in sorted(versions.items()):add('tool:'+key,(str(tools[key])+'\n'+val).encode('utf-8'))
    # build.rs provenance is based on the resolved HEAD.
    head=subprocess.check_output(['git','-C',str(root),'rev-parse','HEAD'],cwd=root,env=env)
    add('HEAD',head)
    return h.hexdigest()
def dep_paths(depfile,cwd,root,target,outdirs):
    line=depfile.read_text(encoding='utf-8').splitlines()[0]
    if ': ' not in line:raise ValueError('malformed dep-info')
    _,tail=line.split(': ',1)
    # Rustc makefile dependency escape for spaces. Windows path separators intact.
    parts=re.findall(r'(?:\\ |[^\s])+',tail)
    local=set(); generated=[]; outside=[]
    for name in parts:
        p=P(name.replace('\\ ',' '));p=canonical_path(p if p.is_absolute() else cwd/p)
        if p.is_relative_to(target):
            if not any(p.is_relative_to(d) for d in outdirs):raise ValueError('unidentified generated root input')
            generated.append(p.name)
        elif p.is_relative_to(root):
            local.add(local_file(root,p))
        else:outside.append(str(p))
    if outside:raise ValueError('unaccounted external root dep-info input')
    if not local:raise ValueError('root dep-info missing local inputs')
    return local,generated
def clippy_run(root,cwd,env,tools,stamp,offline,log):
    assert re.fullmatch(r'[0-9a-f]{64}',stamp)
    argv=[str(tools['cargo']),'clippy','--locked']
    if offline:argv.append('--offline')
    argv+=['--bin','bando-hub-egui','--no-deps','--message-format=json','--','-A','clippy::all',
      '-D','clippy::disallowed_methods','-D','unfulfilled_lint_expectations',
      '--check-cfg=cfg(asterism_guard_receipt,values(any()))','-D','unexpected_cfgs',
      '--cfg',f'{RECEIPT}="{stamp}"']
    # Explicit child environment exactly the audited copy; no parameter injection.
    cp=run(argv,cwd=cwd,env=env,check=False,capture_output=True,encoding='utf-8',errors='replace')
    log.write_text(cp.stdout,encoding='utf-8')
    log.with_suffix('.stderr').write_text(cp.stderr,encoding='utf-8')
    if cp.returncode:
        for s in cp.stdout.splitlines():
            try:r=json.loads(s)
            except ValueError:continue
            if r.get('reason')=='compiler-message' and r.get('message',{}).get('level')=='error':
                print(r['message'].get('rendered') or r['message'].get('message'))
        print('Clippy failure',cp.returncode);return cp.returncode,None,None,None
    rows=[json.loads(s) for s in cp.stdout.splitlines() if s.startswith('{')]
    roots=[r for r in rows if r.get('reason')=='compiler-artifact' and r.get('target',{}).get('name')=='bando-hub-egui' and r.get('target',{}).get('kind')==['bin']]
    if len(roots)!=1:raise ValueError('expected one root bin artifact')
    a=roots[0];f=P(a['filenames'][0]); dep=f.parent/(f.stem.removeprefix('lib')+'.d')
    target=P(env.get('CARGO_TARGET_DIR',str(cwd/'target')))
    target=(target if target.is_absolute() else cwd/target).resolve(strict=True)
    outs=[P(r['out_dir']).resolve(strict=True) for r in rows if r.get('reason')=='build-script-executed' and 'bando-hub-egui' in r.get('package_id','')]
    local,gen=dep_paths(dep,cwd,root,target,outs)
    fresh=a.get('fresh')
    return 0,local,gen,fresh
def main():
    ap=argparse.ArgumentParser()
    ap.add_argument('--offline',action='store_true',help='Use the existing local dependency cache only')
    a=ap.parse_args();root=P(__file__).resolve(strict=True).parent.parent;cwd=root/'egui-app'
    a.log_dir=cwd/'target'/'ui-api-guard';a.log_dir.mkdir(parents=True,exist_ok=True)
    t=time.perf_counter()
    env,home,ch,locations=prep_env(cwd);tools,versions=exact_tools(cwd,env)
    configs=guard.collect_effective_configs(cwd,home,ch,env,locations)
    # Manifest lint overrides are part of the verified closure.
    for rel in ('Cargo.toml','egui-app/Cargo.toml','crates/bando-data-access/Cargo.toml','crates/asterism-license-server/Cargo.toml','src-tauri/Cargo.toml'):
        p=root/rel
        if p.is_file():configs[rel]=p.read_text(encoding='utf-8')
    clippy=(cwd/'clippy.toml').read_text(encoding='utf-8')
    for d in (cwd,*cwd.parents):
        for name in ('clippy.toml','.clippy.toml'):
            p=d/name
            if p.exists() and p != cwd/'clippy.toml':raise ValueError('conflicting Clippy config')
    ok,msg=guard.config_ok(clippy,scope.ARGS,configs,env)
    if not ok:raise ValueError(msg)
    manifest=json.loads((P(__file__).parent/'egui-ui-api-approved-paths.json').read_text(encoding='utf-8'))
    extras=set()
    # Up to three passes if new dependency inputs discovered; snapshot rechecks after run.
    for passno in (1,2,3):
        paths,fs=inputs(root,extras)
        ok,msg=guard.verify(root,fs,manifest)
        if not ok:raise ValueError(msg)
        if any(RECEIPT in s for s in fs.values()):raise ValueError('reserved receipt referenced by Rust source')
        digest=receipt(root,paths,configs,env,tools,versions)
        start=time.perf_counter()
        code,local,generated,fresh=clippy_run(root,cwd,env,tools,digest,a.offline,a.log_dir/f'pass{passno}.jsonl')
        if code:return code
        after,afs=inputs(root,extras)
        newconfigs=guard.collect_effective_configs(cwd,home,ch,env,locations)
        for rel in ('Cargo.toml','egui-app/Cargo.toml','crates/bando-data-access/Cargo.toml','crates/asterism-license-server/Cargo.toml','src-tauri/Cargo.toml'):
            p=root/rel
            if p.is_file():newconfigs[rel]=p.read_text(encoding='utf-8')
        after_digest=receipt(root,after,newconfigs,env,tools,versions)
        if after_digest!=digest or paths!=after:raise ValueError('inputs changed during check')
        missing=local-paths
        print(json.dumps({'pass':passno,'inputs':len(paths),'root_dep_inputs':len(local),'new':len(missing),'generated':generated,'root_fresh':fresh,'receipt':digest,'seconds':round(time.perf_counter()-start,3)},ensure_ascii=False))
        if not missing:
            print('GUARD PASS total_seconds',round(time.perf_counter()-t,3));return 0
        extras|=missing
    raise ValueError('dep-info input closure did not converge')
if __name__=='__main__':
    try:sys.exit(main())
    except (ValueError,OSError,subprocess.CalledProcessError) as e:print('GUARD REJECT',str(e),file=sys.stderr);sys.exit(2)
