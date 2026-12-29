"""Supplement the compiler lint with canonical scope and environment checks."""
import re, collections, pathlib, tomllib
import egui_ui_guard_scope as old

class LexError(ValueError): pass
RAW=re.compile(r'(?:br|cr|r)(\#*)"')
IDENT=re.compile(r'(?:r#)?[A-Za-z_][A-Za-z_0-9]*')

def lex(s):
    """Small conservative lexer; does not expand macros or claim full Rust AST."""
    out=[]; i=0
    while i<len(s):
        if s[i].isspace(): i+=1; continue
        if s.startswith('//',i):
            p=s.find('\n',i+2); i=len(s) if p<0 else p+1; continue
        if s.startswith('/*',i):
            i+=2; depth=1
            while i<len(s) and depth:
                if s.startswith('/*',i): depth+=1; i+=2
                elif s.startswith('*/',i): depth-=1; i+=2
                else: i+=1
            if depth: raise LexError('unclosed comment')
            continue
        start=i
        raw=RAW.match(s,i)
        if raw:
            end_marker='"'+raw.group(1); begin=raw.end(); end=s.find(end_marker,begin)
            if end<0: raise LexError('unclosed raw string')
            i=end+len(end_marker); out.append(('literal',start,i)); continue
        if s[i]=='"' or s[i:i+2] in ('b"','c"'):
            i+=2 if s[i]!='"' else 1
            while i<len(s) and s[i]!='"':
                i+=2 if s[i]=='\\' else 1
            if i>=len(s): raise LexError('unclosed string')
            i+=1; out.append(('literal',start,i)); continue
        # Character vs lifetime: char has a closing quote after a single codepoint or escape.
        if s[i]=="'" or s[i:i+2]=="b'":
            prefix=1 if s[i]=="'" else 2
            j=i+prefix
            if j<len(s):
                if s[j]=='\\':
                    j+=1
                    if s[j:j+2]=='u{':
                        k=s.find('}',j+2); j=k+1 if k>=0 else len(s)
                    elif s[j:j+1]=='x': j+=3
                    else: j+=1
                else: j+=1
                if j<len(s) and s[j]=="'":
                    i=j+1; out.append(('literal',start,i)); continue
        ident=IDENT.match(s,i)
        if ident:
            i=ident.end(); out.append((ident.group().removeprefix('r#'),start,i)); continue
        out.append((s[i],i,i+1)); i+=1
    return out

def attr_scan(s):
    ts=lex(s); vals=[x[0] for x in ts]; direct=[]; conditional=[]
    pairs={'(':')','[':']','{':'}'}
    i=0
    while i<len(vals):
        if vals[i]!='#': i+=1; continue
        start=i; j=i+1
        if vals[j:j+1]==['!']: j+=1
        if vals[j:j+1]!=['[']: i+=1; continue
        j+=1
        if j>=len(vals): raise LexError('attribute truncated')
        kind=vals[j]; stack=[']']; k=j
        while k<len(vals) and stack:
            v=vals[k]
            if v in pairs: stack.append(pairs[v])
            elif v in (')',']','}'):
                if v!=stack[-1]: raise LexError('attribute delimiter mismatch')
                stack.pop()
            k+=1
        if stack: raise LexError('attribute not closed')
        if kind=='path': direct.append((ts[start][1],ts[k-1][2]))
        if kind=='cfg_attr':
            if any(vals[n:n+2]==['path','='] for n in range(j+1,k-1)):
                conditional.append((ts[start][1],ts[k-1][2]))
        i=k
    return direct,conditional

def contains_path_attr(s):
    try:
        direct,conditional=attr_scan(s)
        return bool(direct or conditional)
    except LexError: return True

def verify(root,fs,approved):
    # Verify approved textual direct attributes are actual tokens, not comment/string look-alikes.
    try:
        for name,content in fs.items():
            direct,conditional=attr_scan(content)
            matches=[m for m in old.PATH.finditer(content)]
            regex_spans={(m.start()+len(m.group(0))-len(m.group(0).lstrip()),m.end()-len(m.group(0))+len(m.group(0).rstrip())) for m in matches}
            if set(direct)!=regex_spans:return False,'noncanonical or non-code direct path: '+name
            if conditional:return False,'conditional path not approved: '+name
    except LexError as e:return False,str(e)
    prior=old.contains_path_attr
    try:
        old.contains_path_attr=contains_path_attr
        return old.verify(root,fs,approved)
    finally: old.contains_path_attr=prior

RESERVED_ENV={
    "CLIPPY_CONF_DIR","CARGO_BUILD_RUSTFLAGS","CARGO_BUILD_RUSTC_WRAPPER",
    "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER","CARGO_BUILD_RUSTC",
    "RUSTFLAGS","CARGO_ENCODED_RUSTFLAGS","RUSTC","RUSTC_WRAPPER","RUSTC_WORKSPACE_WRAPPER",
    "CARGO_BUILD_RUSTDOC","CARGO_BUILD_RUSTDOCFLAGS","RUSTC_BOOTSTRAP","RUSTDOC","RUSTDOCFLAGS","CARGO_ENCODED_RUSTDOCFLAGS",
    "CARGO_ALIAS_CLIPPY","CARGO_BUILD_TARGET","CARGO_PROFILE_DEV_DEBUG_ASSERTIONS"
}
RESERVED_CFG={"rustflags","rustc","rustc-wrapper","rustc-workspace-wrapper","clippy-conf-dir","rustdoc","rustdocflags","rustc-bootstrap"}
CONTROLLED_LOCATION={"HOME","CARGO_HOME","USERPROFILE"}
def reserved_env(k):
    return k in RESERVED_ENV or (k.startswith("CARGO_TARGET_") and k.endswith("_RUSTFLAGS"))
def walk_keys(obj,trail=()):
    if isinstance(obj,dict):
        for k,v in obj.items():
            nxt=trail+(str(k).lower().replace('_','-'),)
            yield nxt; yield from walk_keys(v,nxt)
    elif isinstance(obj,list):
        for v in obj: yield from walk_keys(v,trail)

def config_ok(clippy,args,configs,env):
    # Presence, not truthiness; inspect every original key without folding duplicates.
    for raw in env:
        k=raw.upper()
        if reserved_env(k):
            return False, "reserved environment: "+k
    try:
        for name,txt in configs.items():
            if name.endswith(('config.toml','/config','\\config')):
                keys=walk_keys(tomllib.loads(txt))
                for trail in keys:
                    if trail in {("alias","clippy"),("build","target"),("profile","dev","debug-assertions")} or trail[-1] in RESERVED_CFG or reserved_env(trail[-1].upper().replace('-','_')) or ("env" in trail[:-1] and trail[-1].upper().replace("-","_") in CONTROLLED_LOCATION):
                        return False,'reserved config key: '+name+':'+'.'.join(trail)
    except (ValueError,TypeError):return False,'invalid config'
    return old.config_ok(clippy,args,configs,env)

def source_snapshot(root):
    fs=old.check_fs(root)
    # Paths and text contents; no claim of catching temporary changes restored before snapshot.
    return {name:(root/name).read_bytes() for name in fs}


def no_links(p):
    for x in (p,*p.parents):
        if x.is_symlink() or getattr(x,"is_junction",lambda:False)():
            raise ValueError("linked config path: "+str(x))

def collect_effective_configs(cwd,home,cargo_home,env,expected_locations):
    """Synthetic fixture: caller supplies pinned absolute locations, not inferred from env.
    Check every ancestor and Cargo home; no Cargo runtime/Windows claim.
    """
    cwd,home,cargo_home=map(pathlib.Path,(cwd,home,cargo_home))
    for x in (cwd,home,cargo_home):
        if not x.is_absolute() or x.resolve()!=x or not x.is_dir(): raise ValueError("noncanonical location")
        no_links(x)
    if expected_locations.get("HOME")!=str(home) or expected_locations.get("CARGO_HOME")!=str(cargo_home):
        raise ValueError("controlled location mismatch")
    seen=set()
    for key,val in env.items():
        k=key.upper()
        if k in CONTROLLED_LOCATION:
            if k in seen or expected_locations.get(k)!=val:
                raise ValueError("unexpected/duplicate location: "+k)
            seen.add(k)
    if not {"HOME","CARGO_HOME"}.issubset(seen):
        raise ValueError("missing controlled location")
    dirs=[p/".cargo" for p in (cwd,*cwd.parents)]+[cargo_home]
    configs={}
    for p in dict.fromkeys(dirs):
        no_links(p)
        choices=[p/"config",p/"config.toml"]
        if all(q.exists() or q.is_symlink() for q in choices):
            raise ValueError("ambiguous Cargo config names: "+str(p))
        for q in choices:
            no_links(q)
            if q.exists():
                if not q.is_file(): raise ValueError("not regular config file")
                configs[str(q)]=q.read_text(encoding="utf-8")
    return configs

def effective_config_ok(clippy,args,cwd,home,cargo_home,env,expected_locations,manifests=None):
    try:
        configs=collect_effective_configs(cwd,home,cargo_home,env,expected_locations)
        if set(configs)&set(manifests or {}):raise ValueError("manifest/config path collision")
        configs.update(manifests or {})
        return config_ok(clippy,args,configs,env)
    except (ValueError,OSError,UnicodeError) as e:return False,str(e)

def run_verified(clippy,args,cwd,home,cargo_home,env,expected_locations,manifests=None,runner=None):
    """Candidate runner. Actual cargo execution not tested here; tests inject a probe runner."""
    import subprocess
    execution_env=dict(env)
    ok,msg=effective_config_ok(clippy,args,cwd,home,cargo_home,execution_env,expected_locations,manifests)
    if not ok:raise ValueError(msg)
    return (runner or subprocess.run)(list(args),cwd=cwd,env=execution_env,check=True)
