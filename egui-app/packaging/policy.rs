use super::{Result,fail,archive,security};
use std::{ffi::OsString,fs,path::{Path,PathBuf}};
#[derive(Default)]
pub struct Options{
    pub full:bool,pub update:bool,pub images:bool,pub licensed:bool,pub help:bool,
    pub baseline:Option<PathBuf>,pub prepared:Option<PathBuf>,pub approval:Option<PathBuf>,
    pub digest:Option<String>,pub prepare_inputs:bool,pub prepare_runtime:bool,pub verify_tools:bool,pub input_digest:Option<String>,
}
impl Options{
    pub fn parse(args:impl IntoIterator<Item=OsString>)->Result<Self>{
        let mut o=Self::default();let mut it=args.into_iter();
        let mut seen=std::collections::BTreeSet::new();
        while let Some(a)=it.next(){
            let key=a.to_str().ok_or("Invalid option")?.to_ascii_lowercase();
            if !seen.insert(key.clone()){return fail("Repeated packaging option");}
            match key.as_str(){
                "-full"=>o.full=true,"-update"=>o.update=true,"-importproductimages"=>o.images=true,"-licensed"=>o.licensed=true,
                "--help"|"-help"|"-h"=>o.help=true,
                "-verifypackagingpython"=>o.verify_tools=true,
                "-baselinezip"=>o.baseline=Some(it.next().ok_or("Missing BaselineZip")?.into()),
                "-preparedocrroot"=>o.prepared=Some(it.next().ok_or("Missing PreparedOcrRoot")?.into()),
                "-approvalmanifest"=>o.approval=Some(it.next().ok_or("Missing ApprovalManifest")?.into()),
                "-approvalsha256"=>o.digest=Some(it.next().ok_or("Missing ApprovalSha256")?.into_string().map_err(|_|"Invalid digest")?),
                "-prepareocrinputs"=>o.prepare_inputs=true,"-prepareocrruntime"=>o.prepare_runtime=true,
                "-inputapprovalsha256"=>o.input_digest=Some(it.next().ok_or("Missing InputApprovalSha256")?.into_string().map_err(|_|"Invalid input approval digest")?),
                _=>return fail(format!("Unknown option: {key}")),
            }
        }
        if o.verify_tools&&seen.len()!=1{return fail("VerifyPackagingPython is an isolated toolchain check");}
        if o.full&&(o.update||o.baseline.is_some())||o.prepared.is_some()&&!o.full{return fail("Conflicting Full/Update/PreparedOcrRoot options");}
        if o.approval.is_some()!=o.digest.is_some(){return fail("Supply both approval parameters");}
        if o.prepare_inputs||o.prepare_runtime{
            if o.prepare_inputs&&o.prepare_runtime||o.full||o.update||o.images||o.licensed||o.baseline.is_some()||o.prepared.is_some()||o.approval.is_some()||o.digest.is_some()||o.prepare_inputs&&o.input_digest.is_some(){return fail("OCR preparation is an isolated candidate operation");}
        }else if o.input_digest.is_some(){return fail("InputApprovalSha256 requires explicit PrepareOcrRuntime");}
        Ok(o)
    }
}
pub fn version(repo:&Path)->Result<String>{
    let manifest=fs::read_to_string(repo.join("egui-app/Cargo.toml"))?;
    let re=regex::Regex::new(r#"(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"\s*$"#)?;
    let package=manifest.split("[dependencies]").next().ok_or("Missing manifest")?;
    Ok(re.captures(package).ok_or("Cannot determine package version")?[1].to_owned())
}
pub fn fingerprint(repo:&Path)->Result<String>{
    // Stable fingerprint role: the logical old path is preserved, physical input is canonical.
    let old=repo.join("src-tauri/resources/ocr/recognize.py");
    match fs::symlink_metadata(&old){
        Ok(_)=>return fail("Retired OCR source still exists"),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
        Err(e)=>return Err(e.into()),
    }
    let mut records=vec!["Windows x64 CPython 3.11|PP-OCRv5_mobile_det|korean_PP-OCRv5_mobile_rec".to_owned()];
    for (role,physical) in [
        ("security/ocr/requirements.lock","security/ocr/requirements.lock"),
        ("src-tauri/resources/ocr/recognize.py","egui-app/assets/ocr/recognize.py"),
        ("scripts/build-fresh-ocr.py","scripts/build-fresh-ocr.py")]{
        let file=repo.join(physical);
        archive::directory(file.parent().ok_or("Missing input parent")?)?;
        records.push(format!("{role}:{}",archive::hash_file(&file)?));
    }
    Ok(archive::hash_bytes(records.join("\n").as_bytes()))
}
pub fn image_name(name:&str)->bool{
    !name.is_empty()&&name!="."&&name!=".."&&name.bytes().all(|b|b.is_ascii_alphanumeric()||b"_.-".contains(&b))&&archive::safe_relative(name)
}
pub fn package_name(version:&str,full:bool,images:bool)->String{
    format!("Asterism-v{version}-{}x64{}.zip",if full{"windows-"}else{"update-"},if images{"-image-migration"}else{""})
}
pub enum Source{Full(PathBuf),Baseline(PathBuf),Existing(PathBuf)}
impl Source{
    pub fn kind(&self)->&str{if matches!(self,Self::Full(_)){"full"}else{"update"}}
    pub fn path(&self)->&Path{match self{Self::Full(p)|Self::Baseline(p)|Self::Existing(p)=>p}}
}
/// Try only compatible automatic baseline candidates. Explicit selections
/// and Full/Existing sources remain single, fail-closed choices.
pub fn choose_approved<T>(candidates:Vec<Source>,mut validate:impl FnMut(&Source)->Result<T>)->Result<(Source,T)>{
    let count=candidates.len();
    for source in candidates{
        println!("[OCR] Checking {} reference: {}",source.kind(),source.path().display());
        match validate(&source){
            Ok(value)=>return Ok((source,value)),
            Err(e) if count==1=>return fail(format!("OCR reference {}: {e}",source.path().display())),
            Err(e)=>eprintln!("[OCR] Rejected reference {}: {e}",source.path().display()),
        }
    }
    fail("No compatible independently approved Full ZIP found. Keep the existing ZIPs; obtain the approved Full ZIP.")
}
fn compatible(root:&Path,fingerprint:&str)->bool{
    archive::directory(root).is_ok()&&archive::required().iter().all(|p|archive::regular(&root.join(p)).is_ok())&&
        fs::read_to_string(root.join("bando-runtime-id.txt")).is_ok_and(|s|s.trim()==fingerprint)
}
pub fn select(repo:&Path,release:&Path,fingerprint:&str,o:&Options)->Result<Vec<Source>>{
    if !o.full{
        if let Some(path)=&o.baseline{
            if !archive::baseline_compatible(path,fingerprint)?{return fail("Specified full ZIP is incompatible");}
            return Ok(vec![Source::Baseline(path.clone())]);
        }
        let re=regex::Regex::new(r"^(?:Asterism|BANDO-HUB)-v[0-9]+\.[0-9]+\.[0-9]+-windows-x64(?:-image-migration)?\.zip$")?;
        let mut candidates=Vec::new();
        for item in fs::read_dir(release)?{
            let item=item?;if re.is_match(&item.file_name().to_string_lossy()){
                if let Ok(m)=archive::regular(&item.path()){candidates.push((m.modified()?,item.path()));}
            }
        }
        candidates.sort_by(|a,b|b.cmp(a));
        let compatible=candidates.into_iter().filter_map(|(_,p)|
            archive::baseline_compatible(&p,fingerprint).unwrap_or(false).then_some(Source::Baseline(p))
        ).collect::<Vec<_>>();
        if !compatible.is_empty(){return Ok(compatible);}
    }
    let configured=security::env_value("BANDO_OCR_RUNTIME_DIR")?.map(PathBuf::from);
    let cache=release.join(format!("ocr-cache-{fingerprint}"));
    if o.update{
        for p in configured.into_iter().chain([cache,release.join("ocr"),repo.join("ocr")]){
            if compatible(&p,fingerprint){return Ok(vec![Source::Existing(p)]);}
        }
        return fail("Update blocked: no compatible approved OCR reference");
    }
    if let Some(p)=o.prepared.as_ref().or(configured.as_ref()){
        if compatible(p,fingerprint){return Ok(vec![Source::Full(p.clone())]);}
        return fail("Explicit OCR runtime incomplete or incompatible");
    }
    for p in [cache,release.join("ocr")]{
        if compatible(&p,fingerprint){return Ok(vec![Source::Full(p)]);}
    }
    fail("Prepare a compatible approved OCR bundle separately; no automatic approval")
}
#[cfg(test)]
mod tests{
    use super::*;
    fn parse(a:&[&str])->Result<Options>{Options::parse(a.iter().map(OsString::from))}

    #[test]fn ocr_fingerprint_canonical_source_preserves_legacy_role(){
        let s=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let role=[("security/ocr/requirements.lock","security/ocr/requirements.lock"),
            ("src-tauri/resources/ocr/recognize.py","egui-app/assets/ocr/recognize.py"),
            ("scripts/build-fresh-ocr.py","scripts/build-fresh-ocr.py")];
        let mut records=vec!["Windows x64 CPython 3.11|PP-OCRv5_mobile_det|korean_PP-OCRv5_mobile_rec".to_owned()];
        for (logical,physical) in role{
            let path=s.0.join(physical);fs::create_dir_all(path.parent().unwrap()).unwrap();fs::write(&path,b"synthetic").unwrap();
            records.push(format!("{logical}:{}",archive::hash_file(&path).unwrap()));
        }
        let expected=archive::hash_bytes(records.join("\n").as_bytes());
        assert_eq!(fingerprint(&s.0).unwrap(),expected);
        let old=s.0.join("src-tauri/resources/ocr/recognize.py");fs::create_dir_all(old.parent().unwrap()).unwrap();fs::write(&old,b"synthetic").unwrap();
        assert!(fingerprint(&s.0).is_err());
        fs::remove_file(&old).unwrap();
        let new=s.0.join("egui-app/assets/ocr/recognize.py");fs::write(&new,b"changed").unwrap();
        assert_ne!(fingerprint(&s.0).unwrap(),expected);
        fs::remove_file(new).unwrap();assert!(fingerprint(&s.0).is_err());
    }
    #[test]fn licensed_option_is_explicit_and_not_an_ocr_or_tool_preparation(){assert!(!parse(&[]).unwrap().licensed);assert!(parse(&["-Licensed","-Update"]).unwrap().licensed);assert!(parse(&["-Licensed","-Full"]).unwrap().licensed);assert!(parse(&["-Licensed","-PrepareOcrInputs"]).is_err());assert!(parse(&["-Licensed","-PrepareOcrRuntime"]).is_err());assert!(parse(&["-Licensed","-VerifyPackagingPython"]).is_err());}
    #[test]fn options_conflict(){assert!(parse(&["-Full","-Update"]).is_err());assert!(parse(&["-PreparedOcrRoot","a"]).is_err());assert!(parse(&["-ApprovalSha256","x"]).is_err());assert!(parse(&["-Full","-Full"]).is_err());assert!(parse(&["-Update","-BaselineZip","a b.zip"]).unwrap().update);}
    #[test]fn selection_full_update_and_explicit_baseline(){
        let s=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let release=s.0.join("release");fs::create_dir(&release).unwrap();
        let fp="a".repeat(64);
        let root=release.join(format!("ocr-cache-{fp}"));fs::create_dir(&root).unwrap();
        for file in archive::required(){
            let p=root.join(&file);fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p,if file=="bando-runtime-id.txt"{fp.as_bytes()}else{b"fixture"}).unwrap();
        }
        assert!(matches!(select(&s.0,&release,&fp,&parse(&["-Full","-PreparedOcrRoot",root.to_str().unwrap()]).unwrap()).unwrap().remove(0),Source::Full(p) if p==root));
        let stage=s.0.join("stage");fs::create_dir(&stage).unwrap();
        archive::copy_tree(&root,&stage.join("ocr")).unwrap();
        for name in ["BANDO-HUB.exe","build-info.json","ocr-required-id.txt"]{fs::write(stage.join(name),b"fixture").unwrap();}
        let baseline=release.join("BANDO-HUB-v0.8.2-windows-x64.zip");
        archive::write_zip(&stage,&baseline).unwrap();
        for options in [parse(&[]).unwrap(),parse(&["-Update"]).unwrap(),parse(&["-BaselineZip",baseline.to_str().unwrap()]).unwrap()]{
            assert!(matches!(select(&s.0,&release,&fp,&options).unwrap().remove(0),Source::Baseline(p) if p==baseline));
        }
        assert!(select(&s.0,&release,&"b".repeat(64),&parse(&["-BaselineZip",baseline.to_str().unwrap()]).unwrap()).is_err());
    }
    #[test]fn automatic_baseline_rejects_unapproved_and_uses_approved(){
        let s=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let release=s.0.join("release");fs::create_dir(&release).unwrap();
        let fp="a".repeat(64);
        let stage=s.0.join("stage");let root=stage.join("ocr");fs::create_dir_all(&root).unwrap();
        for file in archive::required(){
            let path=root.join(&file);fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path,if file=="bando-runtime-id.txt"{fp.as_bytes()}else{b"fixture"}).unwrap();
        }
        for name in ["BANDO-HUB.exe","build-info.json","ocr-required-id.txt"]{fs::write(stage.join(name),b"fixture").unwrap();}
        let approved=release.join("BANDO-HUB-v0.8.2-windows-x64.zip");
        archive::write_zip(&stage,&approved).unwrap();
        let manifest=s.0.join("approval.json");
        let bytes=archive::inventory_bytes(archive::tree_hashes(&root).unwrap()).unwrap();
        let digest=archive::hash_bytes(&bytes);fs::write(&manifest,bytes).unwrap();
        let inventory=archive::Inventory::load(&manifest,&digest).unwrap();
        fs::write(root.join("runtime/python.exe"),b"modified").unwrap();
        let rejected=release.join("Asterism-v0.8.3-windows-x64.zip");
        archive::write_zip(&stage,&rejected).unwrap();
        // Set a deterministic newer timestamp; do not rely on clock resolution.
        let old=std::time::SystemTime::UNIX_EPOCH+std::time::Duration::from_secs(1_700_000_000);
        fs::File::options().write(true).open(&approved).unwrap().set_modified(old).unwrap();
        fs::File::options().write(true).open(&rejected).unwrap().set_modified(old+std::time::Duration::from_secs(60)).unwrap();
        let validate=|source:&Source|inventory.verify_baseline(source.path(),&fp);
        let candidates=select(&s.0,&release,&fp,&parse(&[]).unwrap()).unwrap();
        assert_eq!(candidates.len(),2);assert_eq!(candidates[0].path(),rejected.as_path());
        let (selected,())=choose_approved(candidates,validate).unwrap();
        assert_eq!(selected.path(),approved.as_path());
        let explicit=parse(&["-BaselineZip",rejected.to_str().unwrap()]).unwrap();
        assert!(choose_approved(select(&s.0,&release,&fp,&explicit).unwrap(),validate).is_err());
        let renamed=release.join(package_name("0.8.2",true,false));
        fs::rename(&approved,&renamed).unwrap();
        let candidates=select(&s.0,&release,&fp,&parse(&[]).unwrap()).unwrap();
        let (selected,())=choose_approved(candidates,validate).unwrap();
        assert_eq!(selected.path(),renamed.as_path());
        fs::remove_file(&renamed).unwrap();
        assert!(choose_approved(select(&s.0,&release,&fp,&parse(&[]).unwrap()).unwrap(),validate).is_err());
        assert!(rejected.exists());
    }
    #[test]fn names(){assert_eq!(package_name("0.8.3",true,false),"Asterism-v0.8.3-windows-x64.zip");assert_eq!(package_name("0.8.3",false,true),"Asterism-v0.8.3-update-x64-image-migration.zip");assert_eq!(package_name("0.8.3",false,false),"Asterism-v0.8.3-update-x64.zip");assert!(!image_name("../a.png"));assert!(image_name("a.png"));}
}
