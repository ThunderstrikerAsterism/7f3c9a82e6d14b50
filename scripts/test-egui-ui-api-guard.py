"""Fast regression checks for the existing local/CI UI API blocker itself."""
from pathlib import Path
import tempfile, unittest, json
import sys
sys.dont_write_bytecode = True
import egui_ui_guard_scope as scope
import egui_ui_guard_policy as policy
ROOT=Path(__file__).resolve().parent.parent
CLIPPY=(ROOT/'egui-app'/'clippy.toml').read_text(encoding='utf-8')
class GuardPolicy(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name)
        for folder in scope.ROOTS:(self.root/folder).mkdir(parents=True)
        self.decl='egui-app/src/main.rs'; self.target='egui-app/src/a.rs'; self.other='egui-app/src/b.rs'
        self.attr='#[path = "a.rs"]'
        self.fs={scope.OWNER:'\n'.join(scope.BLOCKS),self.decl:self.attr+'\nmod a;',self.target:'fn a(){}',self.other:'fn b(){}'}
        self.approved={self.decl:[(self.attr,self.target)]}
    def verify(self,changes=None):
        return policy.verify(self.root,{**self.fs,**(changes or {})},self.approved)[0]
    def test_normal_scope_passes(self):
        self.assertTrue(self.verify())
    def test_reserved_lint_and_include_rejected(self):
        for s in ('#[allow(clippy::disallowed_methods)] fn b(){}','#![allow(clippy::restriction)]','include /* trivia */ !("x.rs");'):
            with self.subTest(s=s):self.assertFalse(self.verify({self.other:s}))
    def test_noncanonical_path_and_nested_cfg_attr_rejected(self):
        for s in ('#[path /* comment */ = "a.rs"] mod b;', '#[cfg_attr(feature="x]y",path="a.rs")] mod b;',
            '#[cfg_attr(feature=r#"x]y"#, cfg_attr(clippy,path="a.rs"))] mod b;',
            '#[cfg_attr(clippy, /* /* ] */ */ path = "a.rs")] mod b;'):
            with self.subTest(s=s):self.assertFalse(self.verify({self.other:s}))
    def test_approved_path_must_be_code(self):
        for s in ('/*\n'+self.attr+'\n*/\nmod a;', 'const S:&str=r##"\n'+self.attr+'\n"##; mod a;'):
            with self.subTest(s=s): self.assertFalse(self.verify({self.decl:s}))
    def test_ordinary_comments_strings_lifetimes_pass(self):
        for s in ('fn f<\'a>(x:&\'a str)->&\'a str{x}', '/* #[cfg_attr(x,path="evil.rs")] */ fn f(){}',
            'const A:&str=r##"#[cfg_attr(x,path="evil.rs")]"##;'):
            with self.subTest(s=s):self.assertTrue(self.verify({self.other:s}))
    def test_exact_two_owner_blocks(self):
        self.assertFalse(self.verify({scope.OWNER:scope.BLOCKS[0]}))
        self.assertFalse(self.verify({scope.OWNER:'\n'.join([*scope.BLOCKS,scope.BLOCKS[0]])}))
    def test_reserved_environment_keys_present_even_empty(self):
        for k in sorted(policy.RESERVED_ENV|{'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS'}):
            for e in ({k:''},{k.lower():''},{k:'unsafe',k.lower():''},{k.lower():'',k:'unsafe'}):
                with self.subTest(k=k,e=list(e)): self.assertFalse(policy.config_ok(CLIPPY,scope.ARGS,{},e)[0])
    def test_unrelated_environment_passes(self):
        self.assertTrue(policy.config_ok(CLIPPY,scope.ARGS,{}, {'http_proxy':'fixture','HTTP_PROXY':'fixture'})[0])
    def test_config_overrides_and_argv_rejected(self):
        for c in ('[build]\nrustflags=["-A"]','[build]\n"rustc"="x"','[target.x]\nrustflags=["-A"]',
                  '[env]\nCLIPPY_CONF_DIR="x"','[env]\nHOME={value="x",force=true}'):
            with self.subTest(c=c):self.assertFalse(policy.config_ok(CLIPPY,scope.ARGS,{'x/.cargo/config.toml':c},{})[0])
        self.assertFalse(policy.config_ok(CLIPPY,scope.ARGS+['-A','clippy::disallowed_methods'],{}, {})[0])
        self.assertFalse(policy.config_ok(CLIPPY,scope.ARGS[:-2],{}, {})[0])
        self.assertTrue(policy.config_ok(CLIPPY,scope.ARGS,{'x/.cargo/config.toml':'[build]\ntarget-dir="target"'},{})[0])
        for c in ('[alias]\nclippy = "check"','[build]\ntarget="x86_64-unknown-linux-gnu"','[profile.dev]\ndebug-assertions=false'):
            with self.subTest(c=c): self.assertFalse(policy.config_ok(CLIPPY,scope.ARGS,{'x/.cargo/config.toml':c},{})[0])
        self.assertTrue(policy.config_ok(CLIPPY,scope.ARGS,{'x/.cargo/config.toml':'[target.x]\nlinker="link.exe"'},{})[0])
    def test_scope_manifest_explicit(self):
        approved=json.loads((ROOT/'scripts/egui-ui-api-approved-paths.json').read_text(encoding='utf-8'))
        self.assertTrue(approved)
        self.assertTrue(all(isinstance(v,list) and v for v in approved.values()))
if __name__=='__main__':unittest.main(verbosity=2)
