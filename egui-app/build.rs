#[path = "build_support/brand_icons.rs"]
mod brand_icons;

fn main() {
    let svg = "assets/branding/Asterism-Mark.svg";
    println!("cargo:rerun-if-changed={svg}");
    println!("cargo:rerun-if-changed=build_support/brand_icons.rs");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    brand_icons::generate(svg, &out).expect("generate Asterism icons from the shared SVG");
    // React __BANDO_BUILD_ID__ uses 'git rev-parse --short=7 HEAD'.
    // Preserve that exact provenance for the native Settings/System tab.
    // HEAD may only contain a symbolic ref, so its contents do not change on
    // a normal commit. Watch the resolved ref and packed refs as well.
    let git_output=|args:&[&str]|{
        std::process::Command::new("git").args(args).output().ok()
            .filter(|result|result.status.success())
            .and_then(|result|String::from_utf8(result.stdout).ok())
            .map(|value|value.trim().to_owned()).filter(|value|!value.is_empty())
    };
    let mut tracked=vec!["HEAD".to_owned(),"packed-refs".to_owned()];
    if let Some(reference)=git_output(&["symbolic-ref","-q","HEAD"]){tracked.push(reference);}
    for reference in tracked{
        if let Some(path)=git_output(&["rev-parse","--git-path",&reference]){
            // Missing loose refs are represented by packed-refs instead.
            if std::path::Path::new(&path).exists(){println!("cargo:rerun-if-changed={path}");}
            else if let Some(parent)=std::path::Path::new(&path).parent(){
                if parent.exists(){println!("cargo:rerun-if-changed={}",parent.display());}
            }
        }
    }
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    let hash=git_output(&["rev-parse","--short=7","HEAD"])
        .or_else(||std::env::var("GITHUB_SHA").ok()
            .filter(|sha|sha.len()>=7&&sha.is_ascii()&&sha.bytes().all(|b|b.is_ascii_hexdigit()))
            .map(|sha|sha[..7].to_owned()))
        .unwrap_or_else(||"확인 불가".to_owned());
    println!("cargo:rustc-env=BANDO_BUILD_ID={hash}");
    #[cfg(target_os = "windows")]
    {
        let mut resource = winres::WindowsResource::new();
        let icon = out.join("Asterism.ico");
        resource.set_icon(icon.to_str().expect("Unicode icon path"));
        resource.set("ProductName", "별무리");
        resource.set("FileDescription", "별무리");
        resource.set("ProductVersion", env!("CARGO_PKG_VERSION"));
        resource.set("FileVersion", env!("CARGO_PKG_VERSION"));
        resource.compile().expect("별무리 Windows 아이콘 삽입 실패");
    }
}
