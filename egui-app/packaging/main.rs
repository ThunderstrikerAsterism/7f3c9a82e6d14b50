//! Native release candidate. The application binary never links this module.
mod archive;
mod metadata;
mod policy;
mod security;
mod python_tools;
mod preparation;
mod acquisition;
mod images;
#[path = "../src/license_trust_config.rs"]
mod trust_config;
mod license_candidate;
use std::{env,fs,io,path::{Path,PathBuf},process::{Command,ExitCode}};
use serde_json::{json,Value};
const RELEASE_EXE:&str = "Asterism.exe";
const LEGACY_EXE:&str = "BANDO-HUB.exe";
type Result<T> = std::result::Result<T,Box<dyn std::error::Error>>;
fn fail<T>(message:impl Into<String>)->Result<T>{Err(io::Error::other(message.into()).into())}
fn run(command:&mut Command)->Result<()>{
    let status=command.status()?;
    if !status.success(){return fail(format!("Command failed: {:?}: {status}",command.get_program()));}
    Ok(())
}
fn capture(command:&mut Command)->Result<String>{
    let out=command.output()?;
    if !out.status.success(){return fail(format!("Command failed: {:?}",command.get_program()));}
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}
fn read_json(path:&Path)->Result<Value>{
    let b=fs::read(path)?;
    Ok(serde_json::from_slice(b.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&b))?)
}
fn write_json(path:&Path,value:&Value)->Result<()>{
    fs::write(path,serde_json::to_vec_pretty(value)?)?;Ok(())
}
struct Scratch(PathBuf);
impl Scratch{
    fn new(parent:&Path)->Result<Self>{
        let path=parent.join(format!("rust-packaging-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&path)?;Ok(Self(path))
    }
}
impl Drop for Scratch{fn drop(&mut self){if let Err(e)=fs::remove_dir_all(&self.0){eprintln!("Temporary packaging cleanup: {e}");}}}
fn copy_file(from:&Path,to:&Path)->Result<()>{
    archive::regular(from)?;
    let mut source=fs::File::open(from)?;
    let mut dest=fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    io::copy(&mut source,&mut dest)?;dest.sync_all()?;Ok(())
}
/// Record elapsed wall time even for a failed stage, without moving any
/// validation past its trust or publication dependency.
fn timed<T>(name:&str,operation:impl FnOnce()->Result<T>)->Result<T>{
    println!("[CHECK] {name}");
    let start=std::time::Instant::now();
    let result=operation();
    println!("[TIME] {name}: {:.3}s ({})",start.elapsed().as_secs_f64(),if result.is_ok(){"PASS"}else{"FAIL"});
    result
}
fn package(repo:&Path,opts:policy::Options)->Result<()>{
    // Native packaging entry point, with independent OCR approval required.
    if !cfg!(all(target_os="windows",target_arch="x86_64")){return fail("Windows x64 required");}
    let release=repo.join("release");
    fs::create_dir_all(&release)?;archive::directory(&release)?;
    // Keep the lock handle open through candidate assembly/publication.
    let _lock=archive::packaging_lock(&release)?;
    if opts.prepare_inputs||opts.prepare_runtime{
        return preparation::execute(repo,&policy::version(repo)?,&opts);
    }
    let license=timed("license candidate build configuration",||license_candidate::Candidate::from_process(opts.licensed))?;
    let version=policy::version(repo)?;
    if version=="0.8.1"{
        return fail("Historical v0.8.1 implicit fresh-baseline packaging is not a current Rust release mode");
    }
    // Fail fast: local configuration and small-file checks before network,
    // large OCR payload hashing/copying, audit bootstrap and release build.
    let commit=timed("local Git checkout and tracked locks",||security::source_checkout(repo))?;
    let approval=timed("independent approval configuration",||security::approval(&opts))?;
    // Explicit invalid approval must still fail before selecting or reading OCR.
    let explicit=approval.map(|(path,digest)|timed("approval manifest SHA256 and schema",||archive::Inventory::load(&path,&digest))).transpose()?;
    let fingerprint=timed("OCR compatibility fingerprint",||policy::fingerprint(repo))?;
    let candidates=timed("OCR reference selection",||policy::select(repo,&release,&fingerprint,&opts))?;
    let lock=repo.join("security/ocr/requirements.lock");
    let (selected,tracked)=policy::choose_approved(candidates,|source|{
        let tracked=if explicit.is_none(){
            Some(timed("tracked independent OCR approval",||security::default_approval(repo,&release,source,&fingerprint))?)
        }else{None};
        let inventory=explicit.as_ref().or(tracked.as_ref()).ok_or("Missing independent OCR approval")?;
        // A baseline is a reference only; nothing from it is copied into Update.
        // Resolve automatic candidates against the independent inventory, not
        // only the compatibility stamp. Both metadata and complete inventory
        // must match independently approved bytes.
        if let policy::Source::Baseline(zip)=source{
            timed("approved wheel metadata preflight",||metadata::verify_zip(&lock,zip,inventory))?;
            // Tracked default approval has already read and verified the entire
            // baseline against a fixed independent inventory. Explicit approval
            // loads only a manifest, so it still needs the full verification.
            if explicit.is_some(){
                timed("complete OCR integrity verification",||inventory.verify_baseline(zip,&fingerprint))?;
            }
        }
        Ok(tracked)
    })?;
    let inventory=explicit.or(tracked).ok_or("Missing independent OCR approval")?;
    println!("[PACKAGE] {}",selected.kind());
    let full=matches!(&selected,policy::Source::Full(_));
    let final_zip=release.join(policy::package_name(&version,full,opts.images));
    timed("output and required local tools",||{
        if fs::symlink_metadata(&final_zip).is_ok(){archive::regular(&final_zip)?;}
        archive::regular(&repo.join("scripts/RUN_BANDO_HUB.cmd"))?;
        if full{
            for path in ["scripts/verify-portable-ocr.py","scripts/run-locked-auditor.py"]{
                archive::regular(&repo.join(path))?;
            }
        }
        capture(Command::new("cargo").current_dir(repo).arg("--version"))?;
        Ok(())
    })?;
    let scratch=Scratch::new(&release)?;
    let stage=scratch.0.join("stage");fs::create_dir(&stage)?;
    let image_hashes=timed("optional product image checks",||{
        if opts.images{Ok(Some(images::stage(repo,&stage)?))}else{Ok(None)}
    })?;
    // Full/Existing retain the original source and staging checks.
    if let policy::Source::Full(root)|policy::Source::Existing(root)=&selected{
        timed("approved wheel metadata preflight",||metadata::verify_approved_tree(&lock,root,&inventory))?;
    }
    timed("exact source security CI",||security::source_ci(repo,&commit))?;
    match &selected{
        policy::Source::Full(root)=>timed("complete OCR integrity verification",||inventory.stage_verified_tree(root,&stage.join("ocr"),&fingerprint))?,
        policy::Source::Existing(root)=>timed("complete OCR integrity verification",||inventory.verify_tree(root,&fingerprint))?,
        policy::Source::Baseline(_)=>{}, // verified when selecting the reference
    }
    if full{
        // Independent hash-locked vulnerability audit of the approved staged OCR.
        timed("full OCR dependency audit",||security::full_dependency_audit(repo,&scratch.0,&stage.join("ocr")))?;
    }
    security::same_checkout(repo,&commit)?;
    // Shared dependency cache for both feature modes; the exclusive lock
    // covers the build and private EXE snapshot.
    let target=repo.join("egui-app/target/packager-release");
    let mut cargo=Command::new("cargo");
    cargo.current_dir(repo).args(["build","--locked","--release","--manifest-path","egui-app/Cargo.toml","--bin","bando-hub-egui","--target","x86_64-pc-windows-msvc","--target-dir"]).arg(&target).arg("--no-default-features");
    if opts.images{cargo.args(["--features","product-image-migration"]);}
    license.configure_build(&mut cargo);
    timed("Release build",||run(&mut cargo))?;
    security::same_checkout(repo,&commit)?;
    let exe=target.join("x86_64-pc-windows-msvc/release/bando-hub-egui.exe");
    let exe_hash=archive::hash_file(&exe)?;
    copy_file(&exe,&stage.join(RELEASE_EXE))?;
    copy_file(&repo.join("scripts/RUN_BANDO_HUB.cmd"),&stage.join("RUN_BANDO_HUB.cmd"))?;
    if full{
        fs::write(stage.join("SETUP_NEW_BANDO_DATABASE.cmd"),include_str!("../../scripts/SETUP_NEW_BANDO_DATABASE.cmd")
            .replace("\r\n","\n").replace('\n',"\r\n"))?;
    }
    fs::write(stage.join("ocr-required-id.txt"),format!("{fingerprint}\r\n"))?;
    let lines=[
        format!("Asterism v{version} - Windows x64"),
        if full{"FULL PACKAGE: extract the entire ZIP before use."}else{"UPDATE ONLY: close the app and extract over the existing compatible installation. Do not delete or replace its ocr folder. If OCR is missing or incompatible, use the full package."}.into(),
        format!("Run {RELEASE_EXE} directly (RUN_BANDO_HUB.cmd is optional)."),
        format!("Keep the ocr folder next to {RELEASE_EXE}."),
        format!("기존 설치 업데이트: 같은 폴더에 압축을 풀고 {RELEASE_EXE}에서 기존 데이터가 보이는지 확인하세요. 확인 후 이전 {LEGACY_EXE}만 삭제하고 바로가기는 새로 만드세요. DB와 ocr 폴더는 그대로 두세요."),
        if opts.images{"MAINTENANCE: import bundled product images into the existing database and remove the verified image pack."}else{"Product images are read from the existing database. Image migration is disabled."}.into(),
        "Close the old app and back up existing business data before upgrading.".into(),
        if full{"FIRST INSTALL ONLY: run SETUP_NEW_BANDO_DATABASE.cmd once if this PC has never used Asterism (including earlier versions named BANDO HUB). Confirm the setup prompt, then open Asterism.exe. Do not use this command to recover a missing database."}
            else{"This update does not contain, initialize or replace a business database."}.into(),
        "The app binds its existing standard production database; the developer TEST launcher is not included.".into(),
    ];
    fs::write(stage.join("README.txt"),format!("\u{feff}{}\r\n",lines.join("\r\n")))?;
    let mut build_info=json!({"commit":commit,"executableSha256":exe_hash.to_uppercase(),"architecture":"Windows x64","version":version,"packageType":selected.kind(),"productImageMigration":opts.images,"ocrFingerprint":fingerprint});
    build_info["licenseMode"]=json!(license.mode());
    if let Some(fingerprint)=license.fingerprint(){build_info["licensePublicKeySha256"]=json!(fingerprint);}
    if full{build_info["firstInstallProfile"]=json!("bandostand-v1");}
    write_json(&stage.join("build-info.json"),&build_info)?;
    let zip=scratch.0.join("candidate.zip");
    let unpacked=scratch.0.join("extracted");
    // OCR is independently verified against the approved inventory above
    // and below. Do not hash the same OCR payload again in the generic ZIP check.
    let expected=archive::package_hashes(&stage,full)?;
    timed("ZIP compression",||archive::write_zip(&stage,&zip))?;
    timed("ZIP extraction",||archive::extract(&zip,&unpacked))?;
    let unpacked_hashes=archive::package_hashes(&unpacked,full)?;
    if unpacked_hashes!=expected{return fail("Extracted archive inventory differs from staged files");}
    if unpacked_hashes.get(RELEASE_EXE)!=Some(&exe_hash){return fail("Extracted EXE hash mismatch");}
    images::verify(&unpacked_hashes,image_hashes.as_ref())?;
    if full{
        let ocr=unpacked.join("ocr");
        timed("extracted OCR integrity",||inventory.verify_tree(&ocr,&fingerprint))?;
        timed("extracted OCR inference",||run(Command::new(ocr.join("runtime/python.exe")).current_dir(repo).args(["-I","-B","-X","utf8"]).arg(repo.join("scripts/verify-portable-ocr.py")).arg(&ocr).arg(repo.join("src-tauri/resources/ocr/recognize.py"))))?;
    }else if unpacked.join("ocr").exists(){return fail("Update unexpectedly includes OCR");}
    security::same_checkout(repo,&commit)?;
    let digest=timed("final archive SHA256",||archive::hash_file(&zip))?;
    timed("publish verified archive",||archive::publish(&zip,&final_zip))?;
    println!("[RELEASE] {}\n[SHA256] {}",final_zip.display(),digest);
    Ok(())
}
fn main()->ExitCode{
    let result=(||{
        let opts=policy::Options::parse(env::args_os().skip(1))?;
        if opts.help{println!("asterism-packager [-Full|-Update] [-BaselineZip PATH] [-PreparedOcrRoot PATH] [-ApprovalManifest PATH -ApprovalSha256 HASH] [-ImportProductImages] [-Licensed] | -PrepareOcrInputs | -PrepareOcrRuntime [-InputApprovalSha256 HASH] | -VerifyPackagingPython");return Ok(());}
        let repo=Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).ok_or("Missing repository root")?;
        if opts.verify_tools{
            if !cfg!(all(target_os="windows",target_arch="x86_64")){return fail("Windows x64 required");}
            let release=repo.join("release");fs::create_dir_all(&release)?;archive::directory(&release)?;
            let scratch=Scratch::new(&release)?;
            python_tools::prepare(repo,&scratch.0,true)?;
            println!("[TOOLS] Verified native bootstrap, isolated CPython, pip and venv import.");
            return Ok(());
        }
        package(repo,opts)
    })();
    match result{Ok(())=>ExitCode::SUCCESS,Err(e)=>{eprintln!("[ERROR] {e}");ExitCode::FAILURE}}
}
