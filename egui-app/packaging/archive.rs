use super::{LEGACY_EXE,RELEASE_EXE,Result,fail};
use std::{collections::{BTreeMap,BTreeSet},fs,io::{self,Read,Write},path::{Path,PathBuf}};
use sha2::{Digest,Sha256};
use zip::{ZipArchive,ZipWriter,CompressionMethod,write::SimpleFileOptions};
const FIXTURES:&[&str]=&[
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-arccos.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-arccosh.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-arcsin.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-arcsinh.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-arctan.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-arctanh.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-cbrt.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-cos.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-cosh.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-exp.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-exp2.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-expm1.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-log.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-log10.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-log1p.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-log2.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-sin.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-sinh.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-tan.csv",
    "runtime/Lib/site-packages/numpy/_core/tests/data/umath-validation-set-tanh.csv",
    "runtime/Lib/site-packages/numpy/random/tests/data/mt19937-testset-1.csv",
    "runtime/Lib/site-packages/numpy/random/tests/data/mt19937-testset-2.csv",
    "runtime/Lib/site-packages/numpy/random/tests/data/pcg64dxsm-testset-1.csv",
    "runtime/Lib/site-packages/numpy/random/tests/data/pcg64dxsm-testset-2.csv",
    "runtime/Lib/site-packages/numpy/random/tests/data/pcg64-testset-1.csv",
    "runtime/Lib/site-packages/numpy/random/tests/data/pcg64-testset-2.csv",
    "runtime/Lib/site-packages/numpy/random/tests/data/philox-testset-1.csv",
    "runtime/Lib/site-packages/numpy/random/tests/data/philox-testset-2.csv",
    "runtime/Lib/site-packages/numpy/random/tests/data/sfc64-testset-1.csv",
    "runtime/Lib/site-packages/numpy/random/tests/data/sfc64-testset-2.csv",
];
fn reparse(m:&fs::Metadata)->bool{
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;m.file_attributes()&0x400!=0||m.file_type().is_symlink()}
    #[cfg(not(windows))]{m.file_type().is_symlink()}
}
pub fn regular(path:&Path)->Result<fs::Metadata>{
    let m=fs::symlink_metadata(path)?;if !m.is_file()||reparse(&m){return fail(format!("Not a regular file: {}",path.display()));}Ok(m)
}
pub fn directory(path:&Path)->Result<()>{
    let full=if path.is_absolute(){path.to_owned()}else{std::env::current_dir()?.join(path)};
    for p in full.ancestors(){
        if p.as_os_str().is_empty(){continue;}
        let m=fs::symlink_metadata(p)?;
        if !m.is_dir()||reparse(&m){return fail(format!("Unsafe directory: {}",p.display()));}
    }
    Ok(())
}
pub fn hash_bytes(data:&[u8])->String{format!("{:x}",Sha256::digest(data))}
fn hash_reader(mut reader:impl Read)->Result<String>{
    let mut h=Sha256::new();let mut buf=[0u8;65536];
    loop{let n=reader.read(&mut buf)?;if n==0{break;}h.update(&buf[..n]);}
    Ok(format!("{:x}",h.finalize()))
}
pub fn hash_file(path:&Path)->Result<String>{regular(path)?;hash_reader(fs::File::open(path)?)}
fn valid_hash(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit())}
pub fn safe_relative(s:&str)->bool{
    !s.is_empty()&&s.split('/').all(|p|{
        let stem=p.split('.').next().unwrap_or("").to_ascii_uppercase();
        !p.is_empty()&&p!="."&&p!=".."&&!p.ends_with(['.',' '])&&
        !p.chars().any(|c|c.is_control()||"\\:<>\"|?*".contains(c))&&
        !matches!(stem.as_str(),"CON"|"PRN"|"AUX"|"NUL"|"COM1"|"COM2"|"COM3"|"COM4"|"COM5"|"COM6"|"COM7"|"COM8"|"COM9"|"LPT1"|"LPT2"|"LPT3"|"LPT4"|"LPT5"|"LPT6"|"LPT7"|"LPT8"|"LPT9")
    })
}
const OCR_ROOTS:&[&str]=&["runtime","models","bundle-info.json","ocr-build-fingerprint.txt","bando-runtime-id.txt"];
const INPUT_ROOTS:&[&str]=&["python-embed.zip","pip-wheel.whl","requirements.lock","wheels","models"];
fn allowed(s:&str,dir:bool)->bool{allowed_in(s,dir,OCR_ROOTS)}
fn allowed_in(s:&str,dir:bool,roots:&[&str])->bool{
    if !safe_relative(s)||!roots.contains(&s.split('/').next().unwrap_or("")){return false;}
    static BLOCKED:std::sync::OnceLock<regex::Regex>=std::sync::OnceLock::new();
    let blocked=BLOCKED.get_or_init(||regex::Regex::new(r"(?i)^(?:\.env(?:\..*)?|.*\.(?:sqlite3?|db)(?:[-.].*)?|.*\.(?:bak|pfx|p12|key|xlsx|xlsm|csv))$").expect("constant regex"));
    let parts:Vec<_>=s.split('/').collect();
    for (i,p) in parts.iter().enumerate(){if blocked.is_match(p)&&!(i+1==parts.len()&&!dir&&FIXTURES.contains(&s)){return false;}}
    true
}
pub fn required()->Vec<String>{
    let mut v=vec!["runtime/python.exe".to_owned(),"bundle-info.json".into(),"bando-runtime-id.txt".into()];
    for model in ["PP-OCRv5_mobile_det","korean_PP-OCRv5_mobile_rec"]{for f in ["inference.json","inference.pdiparams","inference.yml"]{v.push(format!("models/{model}/{f}"));}}
    v
}
fn walk_filtered(root:&Path,skip_ocr:bool)->Result<Vec<(String,PathBuf,bool)>>{
    directory(root)?;let mut out=Vec::new();let mut pending=vec![root.to_owned()];let mut seen=BTreeSet::new();
    while let Some(dir)=pending.pop(){
        for entry in fs::read_dir(dir)?{
            let path=entry?.path();let m=fs::symlink_metadata(&path)?;
            if reparse(&m)||!m.is_dir()&&!m.is_file(){return fail("Nonregular tree entry");}
            let relative=path.strip_prefix(root)?.to_str().ok_or("Non-Unicode package path")?.replace('\\',"/");
            if !safe_relative(&relative)||!seen.insert(relative.to_lowercase()){return fail("Unsafe or duplicate tree path");}
            if skip_ocr&&relative.eq_ignore_ascii_case("ocr"){
                if relative!="ocr"||!m.is_dir(){return fail("Invalid OCR directory");}
                continue;
            }
            if m.is_dir(){pending.push(path.clone());}
            out.push((relative,path,m.is_dir()));
        }
    }
    out.sort_by(|a,b|a.0.cmp(&b.0));Ok(out)
}
fn walk(root:&Path)->Result<Vec<(String,PathBuf,bool)>>{walk_filtered(root,false)}
pub fn package_hashes(root:&Path,full:bool)->Result<BTreeMap<String,String>>{
    if full{directory(&root.join("ocr"))?;}
    else if fs::symlink_metadata(root.join("ocr")).is_ok(){return fail("Update unexpectedly includes OCR");}
    let mut result=BTreeMap::new();
    for (name,path,dir) in walk_filtered(root,full)?{
        if !dir{result.insert(name,hash_file(&path)?);}
    }
    Ok(result)
}
/// Windows exclusive open; keep the file itself so a crash releases the
/// handle automatically and a new process never races a lock-file deletion.
pub fn packaging_lock(release:&Path)->Result<fs::File>{
    directory(release)?;
    let path=release.join(".bando-packager.lock");
    if fs::symlink_metadata(&path).is_ok(){regular(&path)?;}
    #[cfg(windows)]{
        use std::os::windows::fs::OpenOptionsExt;
        let file=fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).custom_flags(0x00200000).open(&path)
            .map_err(|e|io::Error::new(e.kind(),format!("Packaging lock unavailable: {e}")))?;
        if reparse(&file.metadata()?)||!file.metadata()?.is_file(){return fail("Invalid packaging lock");}
        Ok(file)
    }
    #[cfg(not(windows))]{fail("Packaging lock requires Windows")}
}
pub fn tree_hashes(root:&Path)->Result<BTreeMap<String,String>>{
    let mut out=BTreeMap::new();for (name,path,dir) in walk(root)?{if !dir{out.insert(name,hash_file(&path)?);}}Ok(out)
}
/// Canonical candidate inventory bytes. Serialization alone is never approval.
pub fn inventory_bytes(hashes:BTreeMap<String,String>)->Result<Vec<u8>>{
    let entries=hashes.into_iter().map(|(path,sha256)|serde_json::json!({"path":path,"sha256":sha256})).collect::<Vec<_>>();
    let mut data=serde_json::to_vec_pretty(&serde_json::json!({"schemaVersion":1,"files":entries}))?;
    data.push(b'\n');Ok(data)
}
pub fn restore_approval(source:&super::policy::Source,path:&Path,digest:&str,fingerprint:&str)->Result<()>{
    let hashes=match source{
        super::policy::Source::Full(root)|super::policy::Source::Existing(root)=>{
            let mut hashes=BTreeMap::new();
            for (name,file,dir) in walk(root)?{
                if !allowed(&name,dir){return fail(format!("Blocked OCR path: {name}"));}
                if !dir{hashes.insert(name,hash_file(&file)?);}
            }
            if fs::read_to_string(root.join("bando-runtime-id.txt"))?.trim()!=fingerprint{return fail("OCR identity mismatch");}
            hashes
        }
        super::policy::Source::Baseline(zip)=>baseline_hashes(zip,fingerprint)?,
    };
    let data=inventory_bytes(hashes)?;
    let found=hash_bytes(&data);
    if !valid_hash(digest)||!found.eq_ignore_ascii_case(digest){
        return fail(format!("Local OCR does not match the independently approved inventory (expected {digest}, reconstructed {found}). Keep the old ZIP; obtain the approved Full ZIP or provide an explicit independently reviewed approval pair."));
    }
    let mut file=fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(&data)?;file.sync_all()?;Ok(())
}
// Temporary staging files do not need separate durable syncs; verify
// their contents independently before use and sync the final archive.
fn copy_temp_hash(from:&Path,to:&Path)->Result<String>{
    regular(from)?;
    let mut input=fs::File::open(from)?;
    let mut output=fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    let mut h=Sha256::new();let mut buffer=[0u8;65536];
    loop{let n=input.read(&mut buffer)?;if n==0{break;}output.write_all(&buffer[..n])?;h.update(&buffer[..n]);}
    output.flush()?;Ok(format!("{:x}",h.finalize()))
}
pub fn copy_tree(root:&Path,dest:&Path)->Result<()>{
    fs::create_dir(dest)?;for (name,path,dir) in walk(root)?{
        let target=dest.join(name);
        if dir{fs::create_dir(&target)?;}else{
            regular(&path)?;let mut input=fs::File::open(&path)?;
            let mut output=fs::OpenOptions::new().write(true).create_new(true).open(target)?;
            io::copy(&mut input,&mut output)?;output.flush()?;
        }
    }Ok(())
}
pub struct Inventory{expected:BTreeMap<String,String>,recorded_names:BTreeSet<String>,manifest:PathBuf}
impl Inventory{
    pub fn load(path:&Path,digest:&str)->Result<Self>{
        Self::load_for(path,digest,OCR_ROOTS,&required())
    }
    pub fn load_inputs(path:&Path,digest:&str)->Result<Self>{
        let mut required=vec!["python-embed.zip".to_owned(),"pip-wheel.whl".into(),"requirements.lock".into()];
        for name in ["PP-OCRv5_mobile_det","korean_PP-OCRv5_mobile_rec"]{
            for file in ["inference.json","inference.pdiparams","inference.yml"]{required.push(format!("models/{name}/{file}"));}
        }
        Self::load_for(path,digest,INPUT_ROOTS,&required)
    }
    fn load_for(path:&Path,digest:&str,roots:&[&str],required:&[String])->Result<Self>{
        regular(path)?;
        let raw=fs::read(path)?;
        if !valid_hash(digest)||!hash_bytes(&raw).eq_ignore_ascii_case(digest){return fail("Independent approval SHA256 mismatch");}
        let v:serde_json::Value=serde_json::from_slice(raw.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&raw))?;
        if v["schemaVersion"]!=1{return fail("Invalid approval schema");}
        let mut expected=BTreeMap::new();
        let mut recorded_names=BTreeSet::new();
        for e in v["files"].as_array().ok_or("Invalid approved files")?{
            let name=e["path"].as_str().ok_or("Missing path")?;
            let hash=e["sha256"].as_str().ok_or("Missing hash")?;
            if !allowed_in(name,false,roots)||!valid_hash(hash)||expected.insert(name.to_lowercase(),hash.to_lowercase()).is_some(){return fail("Invalid or duplicate approved path");}
            recorded_names.insert(name.to_owned());
        }
        if required.iter().any(|p|!expected.contains_key(&p.to_lowercase())){return fail("Required OCR component missing from inventory");}
        Ok(Self{expected,recorded_names,manifest:fs::canonicalize(path)?})
    }
    /// Bind early metadata parsing to the same independently approved bytes
    /// subsequently checked by the complete inventory verification.
    pub fn verify_file_bytes(&self,name:&str,raw:&[u8])->Result<()>{
        if !allowed(name,false)||self.expected.get(&name.to_lowercase())!=Some(&hash_bytes(raw)){
            return fail(format!("Metadata differs from independent approval: {name}"));
        }
        Ok(())
    }
    pub fn stage_verified_tree(&self,root:&Path,dest:&Path,fingerprint:&str)->Result<()>{
        self.stage_verified_for(root,dest,OCR_ROOTS)?;
        self.verify_tree(dest,fingerprint)
    }
    pub fn stage_verified_inputs(&self,root:&Path,dest:&Path)->Result<()>{
        self.stage_verified_for(root,dest,INPUT_ROOTS)?;
        self.verify_inputs(dest)
    }
    // Bind the source read to the private copy, then independently read
    // the destination before it can be used. Shared by runtime and input staging.
    fn stage_verified_for(&self,root:&Path,dest:&Path,roots:&[&str])->Result<()>{
        if self.manifest.starts_with(fs::canonicalize(root)?){return fail("Approval manifest must be outside OCR tree");}
        let entries=walk(root)?;
        let mut names=BTreeSet::new();
        for (name,_,dir) in &entries{
            if !allowed_in(name,*dir,roots){return fail(format!("Blocked OCR path: {name}"));}
            if !dir{names.insert(name.to_lowercase());}
        }
        if names!=self.expected.keys().cloned().collect::<BTreeSet<_>>(){return fail("Approved OCR paths differ from inventory");}
        fs::create_dir(dest)?;
        for (name,path,dir) in entries{
            let target=dest.join(&name);
            if dir{fs::create_dir(&target)?;}
            else if self.expected.get(&name.to_lowercase())!=Some(&copy_temp_hash(&path,&target)?){
                return fail(format!("Approved OCR source hash differs: {name}"));
            }
        }
        Ok(())
    }
    pub fn verify_tree(&self,root:&Path,fingerprint:&str)->Result<()>{
        self.verify_tree_for(root,OCR_ROOTS,false)?;
        if fs::read_to_string(root.join("bando-runtime-id.txt"))?.trim()!=fingerprint{return fail("OCR identity mismatch");}
        Ok(())
    }
    pub fn verify_inputs(&self,root:&Path)->Result<()>{self.verify_tree_for(root,INPUT_ROOTS,false)}
    // A candidate review is a record of the original spelling as well as
    // the bytes. Do not change Windows case-insensitive approval semantics.
    pub fn verify_input_review(&self,root:&Path)->Result<()>{self.verify_tree_for(root,INPUT_ROOTS,true)}
    fn verify_tree_for(&self,root:&Path,roots:&[&str],exact_names:bool)->Result<()>{
        if self.manifest.starts_with(fs::canonicalize(root)?){return fail("Approval manifest must be outside OCR tree");}
        let mut seen=BTreeMap::new();
        for (name,path,dir) in walk(root)?{
            if !allowed_in(&name,dir,roots){return fail(format!("Blocked OCR path: {name}"));}
            if !dir{
                if exact_names&&!self.recorded_names.contains(&name){return fail("Candidate review path spelling differs");}
                seen.insert(name.to_lowercase(),hash_file(&path)?);
            }
        }
        if seen!=self.expected{return fail("Approved OCR tree differs from inventory");}
        Ok(())
    }
    pub fn matches_baseline_hashes(&self,hashes:&BTreeMap<String,String>)->bool{
        hashes.len()==self.expected.len()&&hashes.iter().all(|(p,h)|self.expected.get(&p.to_lowercase())==Some(h))
    }
    pub fn verify_baseline(&self,path:&Path,fingerprint:&str)->Result<()>{
        if !self.matches_baseline_hashes(&baseline_hashes(path,fingerprint)?){return fail("Approved baseline differs from inventory");}
        Ok(())
    }
}
// Only read-only baseline inspection accepts the historical Windows ZIP
// separator. Extraction and new archive creation retain their strict policy.
pub fn baseline_name(name:&str)->String{name.replace('\\',"/")}
pub fn baseline_hashes(path:&Path,fingerprint:&str)->Result<BTreeMap<String,String>>{
    regular(path)?;let mut zip=ZipArchive::new(fs::File::open(path)?)?;
    let mut seen=BTreeMap::new();let mut names=BTreeSet::new();let mut stamp=None;
    for i in 0..zip.len(){
        let mut entry=zip.by_index(i)?;
        let name=baseline_name(&entry.name()?);if !name.to_ascii_lowercase().starts_with("ocr/"){continue;}
        let dir=entry.is_dir();let relative=name[4..].trim_end_matches('/');
        if relative.is_empty()&&dir{continue;}
        if !allowed(relative,dir)||entry.unix_mode().is_some_and(|m|m&0o170000==0o120000){return fail("Unsafe baseline entry");}
        if !names.insert(relative.to_lowercase()){return fail("Duplicate baseline entry");}
        if dir{if entry.size()!=0{return fail("Nonempty directory entry");}continue;}
        let hash=if relative=="bando-runtime-id.txt"{
            if entry.size()>128{return fail("Oversized OCR identity");}
            let mut data=Vec::new();entry.read_to_end(&mut data)?;
            stamp=Some(String::from_utf8(data.clone())?);hash_bytes(&data)
        }else{hash_reader(&mut entry)?};
        seen.insert(relative.to_owned(),hash);
    }
    if stamp.as_deref().map(str::trim)!=Some(fingerprint){return fail("OCR baseline identity mismatch");}
    Ok(seen)
}
pub fn baseline_compatible(path:&Path,fingerprint:&str)->Result<bool>{
    regular(path)?;let mut a=ZipArchive::new(fs::File::open(path)?)?;
    let mut required:BTreeSet<_>=required().into_iter().map(|p|format!("ocr/{p}")).collect();
    required.extend(["ocr-required-id.txt","build-info.json"].into_iter().map(str::to_owned));
    let mut has_app=false;
    let mut compatible=false;
    for i in 0..a.len(){
        let mut e=a.by_index(i)?;let name=baseline_name(&e.name()?);
        if !e.is_dir()&&e.size()>0&&matches!(name.as_str(),RELEASE_EXE|LEGACY_EXE|"별무리.exe"){has_app=true;}
        if required.contains(&name)&&!e.is_dir()&&e.size()>0{
            required.remove(&name);
            if name=="ocr/bando-runtime-id.txt"{
                if e.size()>128{return Ok(false);}
                let mut s=String::new();e.read_to_string(&mut s)?;compatible=s.trim()==fingerprint;
            }
        }
    }
    Ok(required.is_empty()&&compatible&&has_app)
}
pub fn write_zip(root:&Path,path:&Path)->Result<()>{
    let mut zip=ZipWriter::new(fs::OpenOptions::new().write(true).create_new(true).open(path)?);
    let opts=SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).compression_level(Some(3));
    for (name,p,dir) in walk(root)?{
        if dir{zip.add_directory(format!("{name}/"),opts)?;}
        else{
            let large=regular(&p)?.len()>=3*1024*1024*1024;
            zip.start_file(name,opts.large_file(large))?;
            io::copy(&mut fs::File::open(p)?,&mut zip)?;
        }
    }
    zip.finish()?.sync_all()?;Ok(())
}
pub fn extract(path:&Path,dest:&Path)->Result<()>{
    regular(path)?;fs::create_dir(dest)?;let mut zip=ZipArchive::new(fs::File::open(path)?)?;let mut seen=BTreeSet::new();
    for i in 0..zip.len(){
        let mut e=zip.by_index(i)?;let name=e.name()?.trim_end_matches('/').to_owned();
        if !safe_relative(&name)||!seen.insert(name.to_lowercase())||e.unix_mode().is_some_and(|m|m&0o170000==0o120000){return fail("Unsafe or duplicate archive entry");}
        let p=dest.join(name);
        if e.is_dir(){if e.size()!=0{return fail("Nonempty archive directory");}fs::create_dir_all(&p)?;}
        else{fs::create_dir_all(p.parent().ok_or("Missing parent")?)?;let mut out=fs::OpenOptions::new().write(true).create_new(true).open(p)?;io::copy(&mut e,&mut out)?;out.flush()?;}
    }
    Ok(())
}
/// Move a prepared tree without replacing a prior candidate.
pub fn publish_new_tree(candidate:&Path,dest:&Path)->Result<()>{
    directory(candidate)?;
    if fs::symlink_metadata(dest).is_ok(){return fail("Candidate already exists; refusing to overwrite");}
    #[cfg(windows)]{
        use std::os::windows::ffi::OsStrExt;
        let wide=|p:&Path|p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
        let (a,b)=(wide(candidate),wide(dest));
        if unsafe{windows_sys::Win32::Storage::FileSystem::MoveFileW(a.as_ptr(),b.as_ptr())}==0{return Err(io::Error::last_os_error().into());}
        Ok(())
    }
    #[cfg(not(windows))]{fail("Candidate publication requires Windows")}
}
pub fn publish(candidate:&Path,dest:&Path)->Result<()>{
    regular(candidate)?;
    if !dest.exists(){
        #[cfg(windows)]{
            use std::os::windows::ffi::OsStrExt;
            let wide=|p:&Path|p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
            let (a,b)=(wide(candidate),wide(dest));
            if unsafe{windows_sys::Win32::Storage::FileSystem::MoveFileW(a.as_ptr(),b.as_ptr())}==0{return Err(io::Error::last_os_error().into());}
        }
        #[cfg(not(windows))]{fs::hard_link(candidate,dest)?;fs::remove_file(candidate)?;}
        return Ok(());
    }
    regular(dest)?;
    let backup=dest.with_extension(format!("zip.{}.bak",uuid::Uuid::new_v4()));
    #[cfg(windows)]{
        use std::os::windows::ffi::OsStrExt;
        let wide=|p:&Path|p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
        let (a,b,c)=(wide(dest),wide(candidate),wide(&backup));
        let ok=unsafe{windows_sys::Win32::Storage::FileSystem::ReplaceFileW(a.as_ptr(),b.as_ptr(),c.as_ptr(),0,std::ptr::null(),std::ptr::null())};
        if ok==0{return Err(io::Error::last_os_error().into());}
    }
    #[cfg(not(windows))]{let _=backup;return fail("Atomic Windows replacement requires Windows");}
    #[cfg(windows)]{Ok(())}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn restore_only_preapproved_inventory_from_tree_and_zip(){
        let s=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let root=s.0.join("ocr");fs::create_dir(&root).unwrap();
        let fp="a".repeat(64);
        for name in required(){
            let p=root.join(&name);fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p,if name=="bando-runtime-id.txt"{fp.as_bytes()}else{b"fixture"}).unwrap();
        }
        let bytes=inventory_bytes(tree_hashes(&root).unwrap()).unwrap();
        let digest=hash_bytes(&bytes);
        let path=s.0.join("approval.json");
        let source=super::super::policy::Source::Full(root.clone());
        restore_approval(&source,&path,&digest,&fp).unwrap();
        assert_eq!(fs::read(&path).unwrap(),bytes);
        Inventory::load(&path,&digest).unwrap().verify_tree(&root,&fp).unwrap();
        let zip=s.0.join("baseline.zip");write_zip(&s.0.join("ocr"),&zip).unwrap();
        // A full archive has an ocr/ prefix, unlike a runtime-only archive.
        fs::remove_file(&zip).unwrap();let stage=s.0.join("stage");fs::create_dir(&stage).unwrap();
        copy_tree(&root,&stage.join("ocr")).unwrap();write_zip(&stage,&zip).unwrap();
        let from_zip=s.0.join("zip-approval.json");
        let baseline=super::super::policy::Source::Baseline(zip);
        restore_approval(&baseline,&from_zip,&digest,&fp).unwrap();
        assert_eq!(fs::read(&from_zip).unwrap(),bytes);
        let rejected=s.0.join("reject.json");
        assert!(restore_approval(&baseline,&rejected,&"0".repeat(64),&fp).is_err());
        assert!(!rejected.exists());
        fs::write(root.join("runtime/python.exe"),b"changed").unwrap();
        assert!(restore_approval(&source,&rejected,&digest,&fp).is_err());
        assert!(!rejected.exists());
    }
    #[test]fn legacy_baseline_separators_are_read_only_and_collisions_rejected(){
        let s=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let fp="a".repeat(64);
        let make=|name:&str,exe:Option<&str>,extra:Option<&str>|{
            let p=s.0.join(name);let mut w=ZipWriter::new(fs::File::create(&p).unwrap());
            for rel in required(){
                w.start_file(format!("ocr/{}",rel).replace('/',"\\"),SimpleFileOptions::default()).unwrap();
                w.write_all(if rel=="bando-runtime-id.txt"{fp.as_bytes()}else{b"fixture"}).unwrap();
            }
            for n in ["ocr-required-id.txt","build-info.json"].into_iter().chain(exe){
                w.start_file(n,SimpleFileOptions::default()).unwrap();w.write_all(b"fixture").unwrap();
            }
            if let Some(n)=extra{w.start_file(n,SimpleFileOptions::default()).unwrap();w.write_all(b"bad").unwrap();}
            w.finish().unwrap();p
        };
        let good=make("legacy.zip",Some(LEGACY_EXE),None);
        let current=make("current.zip",Some(RELEASE_EXE),None);
        assert!(baseline_compatible(&current,&fp).unwrap());
        let previous=make("previous.zip",Some("별무리.exe"),None);
        assert!(baseline_compatible(&previous,&fp).unwrap());
        assert!(!baseline_compatible(&make("missing-app.zip",None,None),&fp).unwrap());
        assert!(baseline_compatible(&good,&fp).unwrap());
        assert_eq!(baseline_hashes(&good,&fp).unwrap().len(),required().len());
        assert!(baseline_hashes(&make("duplicate.zip",Some(LEGACY_EXE),Some("ocr/runtime/python.exe")),&fp).is_err());
        assert!(baseline_hashes(&make("traversal.zip",Some(LEGACY_EXE),Some("ocr\\runtime\\..\\bad")),&fp).is_err());
    }
    #[test]fn path_policy(){for p in ["../a","a/../b","a\\b","C:/a","a//b","a/CON","a.","a "]{assert!(!safe_relative(p),"{p}");}assert!(allowed("runtime/python.exe",false));assert!(!allowed("runtime/.env",false));assert!(!allowed("runtime/customer.db",false));assert!(!allowed("runtime/test.csv",false));assert!(allowed(FIXTURES[0],false));assert!(!allowed(FIXTURES[0],true));}
    #[test]fn zip_roundtrip(){let s=crate::Scratch::new(&std::env::temp_dir()).unwrap();let root=s.0.join("source");fs::create_dir(&root).unwrap();fs::write(root.join(".hidden"),b"sample").unwrap();fs::write(root.join(RELEASE_EXE),b"synthetic").unwrap();let zip=s.0.join("test.zip");write_zip(&root,&zip).unwrap();let out=s.0.join("out");extract(&zip,&out).unwrap();assert_eq!(tree_hashes(&root).unwrap(),tree_hashes(&out).unwrap());}
    #[test]fn inventory_rejects_modified_missing_and_extra_files(){
        let scratch=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let root=scratch.0.join("ocr");fs::create_dir(&root).unwrap();
        let fingerprint="a".repeat(64);
        let mut entries=Vec::new();
        for name in required(){
            let path=root.join(&name);fs::create_dir_all(path.parent().unwrap()).unwrap();
            let bytes=if name=="bando-runtime-id.txt"{fingerprint.as_bytes()}else{b"synthetic"};
            fs::write(path,bytes).unwrap();
            entries.push(serde_json::json!({"path":name,"sha256":hash_bytes(bytes)}));
        }
        let manifest=scratch.0.join("approval.json");
        crate::write_json(&manifest,&serde_json::json!({"schemaVersion":1,"files":entries})).unwrap();
        let digest=hash_file(&manifest).unwrap();
        let approved=Inventory::load(&manifest,&digest).unwrap();
        approved.verify_tree(&root,&fingerprint).unwrap();
        fs::write(root.join("runtime/unapproved"),b"extra").unwrap();
        assert!(approved.verify_tree(&root,&fingerprint).is_err());
        fs::remove_file(root.join("runtime/unapproved")).unwrap();
        fs::write(root.join("runtime/python.exe"),b"modified").unwrap();
        assert!(approved.verify_tree(&root,&fingerprint).is_err());
        fs::remove_file(root.join("runtime/python.exe")).unwrap();
        assert!(approved.verify_tree(&root,&fingerprint).is_err());
        assert!(Inventory::load(&manifest,&"b".repeat(64)).is_err());
    }
    #[cfg(windows)]
    #[test]fn publish_preserves_previous_zip(){
        let scratch=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let target=scratch.0.join("BANDO-HUB.zip");let candidate=scratch.0.join("candidate.zip");
        fs::write(&target,b"old").unwrap();fs::write(&candidate,b"new").unwrap();
        publish(&candidate,&target).unwrap();assert_eq!(fs::read(&target).unwrap(),b"new");
        let backup=fs::read_dir(&scratch.0).unwrap().filter_map(|x|x.ok()).find(|e|e.file_name().to_string_lossy().ends_with(".bak")).unwrap();
        assert_eq!(fs::read(backup.path()).unwrap(),b"old");
        assert!(publish(&candidate,&target).is_err());assert_eq!(fs::read(&target).unwrap(),b"new");
    }
    #[test]fn verified_copy_hashes_source_and_reads_destination(){
        let s=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let root=s.0.join("ocr");fs::create_dir(&root).unwrap();
        let fp="a".repeat(64);
        for name in required(){
            let p=root.join(&name);fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p,if name=="bando-runtime-id.txt"{fp.as_bytes()}else{b"synthetic"}).unwrap();
        }
        let entries=tree_hashes(&root).unwrap().into_iter().map(|(path,sha256)|serde_json::json!({"path":path,"sha256":sha256})).collect::<Vec<_>>();
        let manifest=s.0.join("approval.json");crate::write_json(&manifest,&serde_json::json!({"schemaVersion":1,"files":entries})).unwrap();
        let approved=Inventory::load(&manifest,&hash_file(&manifest).unwrap()).unwrap();
        let dest=s.0.join("dest");approved.stage_verified_tree(&root,&dest,&fp).unwrap();
        assert_eq!(tree_hashes(&root).unwrap(),tree_hashes(&dest).unwrap());
        fs::write(root.join("runtime/python.exe"),b"tampered").unwrap();
        assert!(approved.stage_verified_tree(&root,&s.0.join("bad"),&fp).is_err());
        fs::write(root.join("runtime/unlisted"),b"extra").unwrap();
        let rejected=s.0.join("rejected");assert!(approved.stage_verified_tree(&root,&rejected,&fp).is_err());assert!(!rejected.exists());
    }
    #[test]fn approved_input_staging_rejects_changed_missing_and_extra_files(){
        let s=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let root=s.0.join("inputs");fs::create_dir(&root).unwrap();
        let mut files=vec!["python-embed.zip".to_owned(),"pip-wheel.whl".into(),"requirements.lock".into(),"wheels/sample.whl".into()];
        for name in ["PP-OCRv5_mobile_det","korean_PP-OCRv5_mobile_rec"]{
            for file in ["inference.json","inference.pdiparams","inference.yml"]{files.push(format!("models/{name}/{file}"));}
        }
        for name in files{
            let p=root.join(name);fs::create_dir_all(p.parent().unwrap()).unwrap();fs::write(p,b"synthetic").unwrap();
        }
        let entries=tree_hashes(&root).unwrap().into_iter().map(|(path,sha256)|serde_json::json!({"path":path,"sha256":sha256})).collect::<Vec<_>>();
        let manifest=s.0.join("approval.json");
        crate::write_json(&manifest,&serde_json::json!({"schemaVersion":1,"files":entries})).unwrap();
        let approved=Inventory::load_inputs(&manifest,&hash_file(&manifest).unwrap()).unwrap();
        let old=fs::read_to_string(&manifest).unwrap().replace("pip-wheel.whl","pip.pyz");
        let old_manifest=s.0.join("old-inputs.json");fs::write(&old_manifest,old).unwrap();
        assert!(Inventory::load_inputs(&old_manifest,&hash_file(&old_manifest).unwrap()).is_err());
        let dest=s.0.join("copied");
        approved.stage_verified_inputs(&root,&dest).unwrap();
        assert_eq!(tree_hashes(&root).unwrap(),tree_hashes(&dest).unwrap());
        fs::write(dest.join("pip-wheel.whl"),b"changed").unwrap();
        assert!(approved.verify_inputs(&dest).is_err());
        fs::write(root.join("wheels/sample.whl"),b"changed").unwrap();
        assert!(approved.stage_verified_inputs(&root,&s.0.join("changed")).is_err());
        fs::remove_file(root.join("wheels/sample.whl")).unwrap();
        let missing=s.0.join("missing");
        assert!(approved.stage_verified_inputs(&root,&missing).is_err());assert!(!missing.exists());
        fs::write(root.join("wheels/sample.whl"),b"synthetic").unwrap();
        fs::write(root.join("wheels/unapproved.whl"),b"extra").unwrap();
        let extra=s.0.join("extra");
        assert!(approved.stage_verified_inputs(&root,&extra).is_err());assert!(!extra.exists());
    }
    #[test]fn package_hashes_skip_only_verified_ocr_subtree(){
        let s=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let root=s.0.join("stage");fs::create_dir_all(root.join("ocr")).unwrap();
        fs::write(root.join("ocr/large"),b"ocr").unwrap();
        fs::write(root.join(RELEASE_EXE),b"exe").unwrap();
        let hashes=package_hashes(&root,true).unwrap();
        assert_eq!(hashes.len(),1);
        assert_eq!(hashes[RELEASE_EXE],hash_bytes(b"exe"));
        assert!(package_hashes(&root,false).is_err());
        fs::remove_dir_all(root.join("ocr")).unwrap();
        assert!(package_hashes(&root,true).is_err());
        assert_eq!(package_hashes(&root,false).unwrap(),hashes);
    }
    #[cfg(windows)]
    #[test]fn package_lock_excludes_concurrent_process_handles_and_releases(){
        let s=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let first=packaging_lock(&s.0).unwrap();
        assert!(packaging_lock(&s.0).is_err());
        drop(first);
        assert!(packaging_lock(&s.0).is_ok());
    }
    #[test]fn reject_traversal(){let s=crate::Scratch::new(&std::env::temp_dir()).unwrap();let zip=s.0.join("bad.zip");let mut w=ZipWriter::new(fs::File::create(&zip).unwrap());w.start_file("../escape",SimpleFileOptions::default()).unwrap();w.write_all(b"x").unwrap();w.finish().unwrap();assert!(extract(&zip,&s.0.join("out")).is_err());assert!(!s.0.join("escape").exists());}
}
