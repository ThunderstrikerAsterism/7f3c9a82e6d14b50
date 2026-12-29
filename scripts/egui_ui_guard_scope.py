"""Conservative source scope and explicit owner policy for the egui guard."""
import argparse, collections, hashlib, json, os, pathlib, re, subprocess, sys, time, tomllib
ROOTS=("egui-app/src","crates/bando-data-access/src","crates/asterism-license-server/src","src-tauri/src")
OWNER="egui-app/src/input/mod.rs"
BLOCKS=(
'''    #[cfg_attr(clippy,expect(clippy::disallowed_methods,reason="shared single-line input constructor"))]
    let editor=egui::TextEdit::singleline(value).font(font)
        .horizontal_align(align).vertical_align(Align::Center)
        .margin(margin).desired_width(width);
    editor''',
'''    #[cfg_attr(clippy,expect(clippy::disallowed_methods,reason="shared multiline input constructor"))]
    let editor=egui::TextEdit::multiline(value).desired_width(width);
    editor''')
METHODS={"eframe::egui::TextEdit::singleline","eframe::egui::TextEdit::multiline","eframe::egui::Ui::text_edit_singleline","eframe::egui::Ui::text_edit_multiline"}
ARGS=["cargo","clippy","--locked","--offline","--bin","bando-hub-egui","--no-deps","--","-A","clippy::all","-D","clippy::disallowed_methods","-D","unfulfilled_lint_expectations"]
PATH=re.compile(r'(?m)^[ \t]*#\[path[ \t]*=[ \t]*"([^"\r\n]+)"[ \t]*\][ \t]*$')
def git(root,*args):
 return subprocess.check_output(["git","-C",str(root),*args],encoding="utf-8")
def trivia(s,i):
 while i<len(s):
  if s[i].isspace(): i+=1;continue
  if s.startswith('//',i):
   k=s.find('\n',i+2);i=len(s) if k<0 else k+1;continue
  if s.startswith('/*',i):
   i+=2;d=1
   while i<len(s) and d:
    if s.startswith('/*',i):d+=1;i+=2
    elif s.startswith('*/',i):d-=1;i+=2
    else:i+=1
   continue
  break
 return i
def contains_macro(s):
 for m in re.finditer(r'\b(?:r#)?include\b',s):
  if s[trivia(s,m.end()):].startswith('!'):return True
 return False
def contains_path_attr(s):
 # Direct path attribute including whitespace/comments; cfg_attr containing a path token
 # is reserved. Conservative text gate; normal approved statements are removed first.
 for m in re.finditer(r'#',s):
  i=trivia(s,m.end())
  if i<len(s) and s[i]=='!':i=trivia(s,i+1)
  if i>=len(s) or s[i]!='[':continue
  i=trivia(s,i+1)
  x=re.match(r'(?:r#)?(path|cfg_attr)\b',s[i:])
  if not x:continue
  if x.group(1)=='path':return True
  # cfg_attr may span newlines. Existing path assignments inside cfg_attr are not approved.
  end=s.find(']',i)
  frag=s[i:] if end<0 else s[i:end]
  for mm in re.finditer(r'\b(?:r#)?path\b',frag):
   if frag[trivia(frag,mm.end()):].startswith('='):return True
 return False
def restriction(s):
 for m in re.finditer(r'\bclippy\b',s):
  i=trivia(s,m.end())
  if s[i:i+1]!=':':continue
  i=trivia(s,i+1)
  if s[i:i+1]!=':':continue
  i=trivia(s,i+1)
  if re.match(r'(?:r#)?restriction\b',s[i:i+35]):return True
 return False
def target_of(root,name,path):
 p=(root/name).parent/path
 resolved=p.resolve()
 if not any(resolved.is_relative_to((root/r).resolve()) for r in ROOTS):raise ValueError("path target escape")
 if resolved.suffix.lower()!='.rs':raise ValueError("not Rust target")
 return resolved.relative_to(root.resolve()).as_posix()
def check_fs(root):
 fs={}
 for rel in ROOTS:
  base=root/rel
  assert base.is_dir()
  for d,ds,ns in os.walk(base,followlinks=False):
   for x in ds+ns:
    q=pathlib.Path(d)/x
    if q.is_symlink() or getattr(q,'is_junction',lambda:False)():raise ValueError("linked source")
   for n in ns:
    f=pathlib.Path(d)/n
    if f.suffix.lower()=='.rs':
     if not f.resolve().is_relative_to(base.resolve()):raise ValueError("source escape")
     fs[f.relative_to(root).as_posix()]=f.read_text(encoding="utf-8-sig")
 return fs
def verify(root,fs,approved):
 try:
  s=fs[OWNER]
  for b in BLOCKS:
   if s.count(b)!=1:return False,"approved builder count"
   s=s.replace(b,"",1)
  for name,content in fs.items():
   subj=s if name==OWNER else content
   records=[(m.group(0).strip(),target_of(root,name,m.group(1))) for m in PATH.finditer(subj)]
   expected=[tuple(r) for r in approved.get(name,[])]
   if collections.Counter(records)!=collections.Counter(expected):return False,"unapproved path: "+name
   for _,dst in records:
    if dst not in fs:return False,"missing path target: "+dst
   subj=PATH.sub("",subj)
   if contains_path_attr(subj):return False,"reserved path attribute: "+name
   if contains_macro(subj):return False,"reserved include invocation: "+name
   if re.search(r'\bdisallowed_methods\b',subj) or restriction(subj):return False,"reserved lint token: "+name
  if set(approved)-set(fs):return False,"missing approved source"
  return True,"2 owner blocks/approved paths"
 except (ValueError,KeyError,UnicodeError) as e:return False,str(e)
def config_ok(clippy,args,configs,env):
 try:
  c=tomllib.loads(clippy)
  if set(c.get("disallowed-methods",[]))!=METHODS:return False,"required 4 methods differ"
  if args!=ARGS:return False,"noncanonical command"
  for name,txt in configs.items():
   t=tomllib.loads(txt)
   # Reserve relevant lint settings and injected flags in checked Cargo configs.
   if re.search(r'\b(?:disallowed[-_]methods|unfulfilled[-_]lint[-_]expectations|restriction)\b',txt):return False,"config lint override: "+name
   if name.endswith("config.toml") or name.endswith("/config"):
    if re.search(r'(?im)\b(?:rustflags|rustc-wrapper|rustc-workspace-wrapper|clippy_conf_dir)\s*=',txt):return False,"config flags/wrapper override: "+name
  if any(env.get(k) for k in ("RUSTFLAGS","CARGO_ENCODED_RUSTFLAGS","RUSTC_WRAPPER","RUSTC_WORKSPACE_WRAPPER")):return False,"ambient flag/wrapper override"
  return True,"methods/command/config fixture"
 except (ValueError,TypeError):return False,"invalid config"
