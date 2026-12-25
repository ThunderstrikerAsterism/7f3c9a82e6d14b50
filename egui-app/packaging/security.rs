use super::{Result,fail,run,capture,policy::Options,python_tools};
use serde_json::Value;
use std::{env,path::{Path,PathBuf},process::Command,time::Duration};
/// Read current-user environment settings without invoking PowerShell.
/// Do not mutate registry or process configuration.
#[cfg(windows)]
fn user_value(name:&str)->Result<Option<String>>{
    use std::ffi::c_void;
    use windows_sys::Win32::System::Registry::{RegGetValueW,HKEY_CURRENT_USER,RRF_RT_REG_SZ,RRF_RT_REG_EXPAND_SZ};
    let wide=|s:&str|s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key=wide("Environment");let value=wide(name);
    let flags=RRF_RT_REG_SZ|RRF_RT_REG_EXPAND_SZ;
    let mut size=0u32;
    let status=unsafe{RegGetValueW(HKEY_CURRENT_USER,key.as_ptr(),value.as_ptr(),flags,std::ptr::null_mut(),std::ptr::null_mut(),&mut size)};
    if matches!(status,2|3){return Ok(None);}
    if status!=0{return Err(std::io::Error::from_raw_os_error(status as i32).into());}
    if size==0{return Ok(None);}
    if size>65536||size%2!=0{return fail("Invalid user environment value size");}
    let mut data=vec![0u16;size as usize/2];
    let status=unsafe{RegGetValueW(HKEY_CURRENT_USER,key.as_ptr(),value.as_ptr(),flags,std::ptr::null_mut(),data.as_mut_ptr().cast::<c_void>(),&mut size)};
    if status!=0{return Err(std::io::Error::from_raw_os_error(status as i32).into());}
    if size%2!=0||size as usize/2>data.len(){return fail("Invalid user environment value");}
    data.truncate(size as usize/2);
    while data.last()==Some(&0){data.pop();}
    if data.contains(&0){return fail("Embedded NUL in user environment");}
    let text=String::from_utf16(&data)?;
    Ok((!text.is_empty()).then_some(text))
}
#[cfg(not(windows))]
fn user_value(_name:&str)->Result<Option<String>>{Ok(None)}
fn process_value(name:&str)->Result<Option<String>>{
    match env::var(name){
        Ok(v)=>Ok((!v.is_empty()).then_some(v)),
        Err(env::VarError::NotPresent)=>Ok(None),
        Err(env::VarError::NotUnicode(_))=>fail("Non-Unicode packaging environment value"),
    }
}
pub fn env_value(name:&str)->Result<Option<String>>{
    if let Some(v)=process_value(name)?{return Ok(Some(v));}
    user_value(name)
}
fn resolve_scope(process:Vec<Option<String>>,user:impl FnOnce()->Result<Vec<Option<String>>>)->Result<Vec<String>>{
    let count=process.len();
    let values=if process.iter().any(Option::is_some){process}else{user()?};
    if values.len()!=count{return fail("Incomplete independent approval configuration");}
    values.into_iter().collect::<Option<Vec<_>>>().ok_or_else(||"Incomplete independent approval configuration; do not mix scopes".into())
}
pub fn scoped_values(names:&[&str])->Result<Vec<String>>{
    let process=names.iter().map(|name|process_value(name)).collect::<Result<Vec<_>>>()?;
    resolve_scope(process,||names.iter().map(|name|user_value(name)).collect::<Result<Vec<_>>>())
}
fn complete_pair(values:Vec<Option<String>>)->Option<(PathBuf,String)>{
    let mut values=values.into_iter();
    Some((PathBuf::from(values.next()??),values.next()??))
}
pub fn approval(o:&Options)->Result<Option<(PathBuf,String)>>{
    if let (Some(p),Some(d))=(&o.approval,&o.digest){return Ok(Some((p.clone(),d.clone())));}
    let names=["BANDO_OCR_APPROVAL_MANIFEST","BANDO_OCR_APPROVAL_SHA256"];
    let process=names.iter().map(|n|process_value(n)).collect::<Result<Vec<_>>>()?;
    if process.iter().any(Option::is_some){
        if let Some(pair)=complete_pair(process){return Ok(Some(pair));}
        println!("[OCR] Ignoring incomplete process approval pair; using tracked independent approval.");
        return Ok(None);
    }
    let user=names.iter().map(|n|user_value(n)).collect::<Result<Vec<_>>>()?;
    if user.iter().any(Option::is_some){
        if let Some(pair)=complete_pair(user){return Ok(Some(pair));}
        println!("[OCR] Ignoring incomplete user approval pair; using tracked independent approval.");
    }
    Ok(None)
}
fn registered_digest(record:&Value)->Result<String>{
    if record["schemaVersion"]!=1||record["purpose"]!="REGISTER_INDEPENDENTLY_REVIEWED_RUNTIME_FOR_PORTABLE_ACCEPTANCE"{
        return fail("Invalid tracked independent OCR review");
    }
    let digest=record["manifestSha256"].as_str().ok_or("Missing independent OCR approval digest")?;
    if digest.len()!=64||!digest.bytes().all(|c|c.is_ascii_hexdigit())||
        record["registeredRuntime"]["manifestSha256"].as_str()!=Some(digest)||
        record["registeredRuntime"]["artifactId"].as_str().is_none_or(|v|v.is_empty()||!v.bytes().all(|b|b.is_ascii_digit())){
        return fail("No registered independent OCR approval matches this review");
    }
    Ok(digest.to_ascii_lowercase())
}
// An independently compared legacy inventory is allowed only as a read-only
// Update baseline. It cannot authorize Full creation or arbitrary variants.
fn reviewed_update_digest(record:&Value,current:&str,fingerprint:&str)->Result<Option<String>>{
    let Some(review)=record.get("reviewedUpdateBaseline")else{return Ok(None);};
    if review["purpose"]!="UPDATE_REFERENCE_ONLY"||review["comparedToManifestSha256"].as_str()!=Some(current){
        return fail("Invalid independently reviewed Update baseline record");
    }
    if review["ocrFingerprint"].as_str()!=Some(fingerprint){return Ok(None);}
    let digest=review["manifestSha256"].as_str().ok_or("Missing reviewed Update baseline digest")?;
    if digest.len()!=64||!digest.bytes().all(|c|c.is_ascii_hexdigit()){
        return fail("Invalid reviewed Update baseline digest");
    }
    Ok(Some(digest.to_ascii_lowercase()))
}
fn approved_baseline(release:&Path,hashes:&std::collections::BTreeMap<String,String>,digests:&[String])->Result<super::archive::Inventory>{
    let data=super::archive::inventory_bytes(hashes.clone())?;
    let found=super::archive::hash_bytes(&data);
    for digest in digests{
        let manifest=release.join(format!("ocr-approval-{digest}.json"));
        if std::fs::symlink_metadata(&manifest).is_ok(){
            let inventory=super::archive::Inventory::load(&manifest,digest)?;
            if inventory.matches_baseline_hashes(hashes){
                println!("[OCR] Using tracked independent approval {digest}; no environment setup required.");
                return Ok(inventory);
            }
        }else if found.eq_ignore_ascii_case(digest){
            let scratch=super::Scratch::new(release)?;
            let candidate=scratch.0.join("approval.json");
            {
                use std::io::Write;
                let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(&candidate)?;
                file.write_all(&data)?;file.sync_all()?;
            }
            super::archive::Inventory::load(&candidate,digest)?;
            super::archive::publish(&candidate,&manifest)?;
            let inventory=super::archive::Inventory::load(&manifest,digest)?;
            println!("[OCR] Using tracked independent approval {digest}; no environment setup required.");
            return Ok(inventory);
        }
    }
    fail(format!("Local OCR does not match an independently approved inventory (reconstructed {found}). Keep the old ZIP; obtain the approved Full ZIP or provide an explicit independently reviewed approval pair."))
}
pub fn default_approval(repo:&Path,release:&Path,source:&super::policy::Source,fingerprint:&str)->Result<super::archive::Inventory>{
    let relative="security/ocr/reviewed-runtime-request.json";
    git(repo,&["ls-files","--error-unmatch",relative])?;
    let record=repo.join(relative);
    super::archive::regular(&record)?;
    let record=super::read_json(&record)?;
    let digest=registered_digest(&record)?;
    if let super::policy::Source::Baseline(zip)=source{
        let mut digests=vec![digest.clone()];
        if let Some(legacy)=reviewed_update_digest(&record,&digest,fingerprint)?{digests.push(legacy);}
        return approved_baseline(release,&super::archive::baseline_hashes(zip,fingerprint)?,&digests);
    }
    let manifest=release.join(format!("ocr-approval-{digest}.json"));
    if !std::fs::symlink_metadata(&manifest).is_ok(){
        // Reconstruct only from the selected local OCR. Never use its own
        // calculated digest as the trusted digest, or download/execute it.
        let scratch=super::Scratch::new(release)?;
        let candidate=scratch.0.join("approval.json");
        super::archive::restore_approval(source,&candidate,&digest,fingerprint)?;
        super::archive::Inventory::load(&candidate,&digest)?;
        super::archive::publish(&candidate,&manifest)?;
    }
    let inventory=super::archive::Inventory::load(&manifest,&digest)?;
    println!("[OCR] Using tracked independent approval {digest}; no environment setup required.");
    Ok(inventory)
}
fn git(repo:&Path,args:&[&str])->Result<String>{capture(Command::new("git").current_dir(repo).args(args))}
pub fn same_checkout(repo:&Path,commit:&str)->Result<()>{
    if git(repo,&["rev-parse","HEAD"])?!=commit||!git(repo,&["status","--porcelain","--untracked-files=normal"])?.is_empty(){return fail("Release checkout changed or dirty");}Ok(())
}
const REQUIRED_DEPENDENCY_JOBS:&[&str]=&["rust (egui-app)","rust (crates/bando-data-access)","rust (egui-app/packaging)","rust (crates/asterism-license-server)","python","xlsx-resource"];
pub fn source_checkout(repo:&Path)->Result<String>{
    let commit=git(repo,&["rev-parse","HEAD"])?;
    if commit.len()!=40||!commit.bytes().all(|c|c.is_ascii_hexdigit()){return fail("Invalid Git commit");}
    same_checkout(repo,&commit)?;
    git(repo,&["ls-files","--error-unmatch","egui-app/Cargo.lock","egui-app/packaging/Cargo.lock","crates/bando-data-access/Cargo.lock","crates/asterism-license-server/Cargo.lock","security/auditor/win32-requirements.lock","security/ocr/requirements.lock"])?;
    Ok(commit)
}
pub fn source_ci(repo:&Path,commit:&str)->Result<()>{
    same_checkout(repo,commit)?;
    let client=reqwest::blocking::Client::builder().timeout(Duration::from_secs(60)).user_agent("BANDO-HUB-packager").redirect(reqwest::redirect::Policy::none()).build()?;
    let api="https://api.github.com/repos/ThunderstrikerAsterism/7f3c9a82e6d14b50";
    let token=std::env::var("ASTERISM_RELEASE_CI_TOKEN").ok().filter(|value|!value.is_empty());
    let get=|url:&str|->Result<Value>{
        let request=client.get(url).header("Accept","application/vnd.github+json");
        let request=match &token{Some(token)=>request.bearer_auth(token),None=>request};
        Ok(request.send()?.error_for_status()?.json()?)
    };
    let runs=get(&format!("{api}/actions/runs?head_sha={commit}&per_page=100"))?;
    let mut pending=Vec::new();
    for (path,jobs) in [
        (".github/workflows/security-gitleaks.yml",&["history"][..]),
        (".github/workflows/security-dependency-audit.yml",REQUIRED_DEPENDENCY_JOBS)
    ]{
        let run=select_run(&runs,commit,path)?;
        let id=run["id"].as_u64().ok_or("Invalid CI run ID")?;
        pending.push((id,run["run_attempt"].as_u64().ok_or("Missing run attempt")?,jobs));
    }
    std::thread::scope(|scope|->Result<()>{
        let handles=pending.into_iter().map(|(id,attempt,jobs)|{
            let get=&get;
            scope.spawn(move ||->std::result::Result<u64,String>{
                let list=get(&format!("{api}/actions/runs/{id}/jobs?per_page=100")).map_err(|e|e.to_string())?;
                verify_jobs(&list,commit,attempt,jobs).map_err(|e|e.to_string())?;
                Ok(id)
            })
        }).collect::<Vec<_>>();
        for handle in handles{
            let id=handle.join().map_err(|_|"CI job query panicked")?.map_err(std::io::Error::other)?;
            println!("[SECURITY] Verified source CI: {id}");
        }
        Ok(())
    })
}
fn page<'a>(v:&'a Value,key:&str)->Result<&'a Vec<Value>>{
    let list=v[key].as_array().ok_or("Missing CI list")?;
    if v["total_count"].as_u64()!=Some(list.len() as u64)||list.len()>100{return fail("Incomplete CI evidence");}Ok(list)
}
fn select_run<'a>(v:&'a Value,sha:&str,path:&str)->Result<&'a Value>{
    let r=page(v,"workflow_runs")?.iter().filter(|x|x["path"]==path&&x["head_sha"]==sha&&x["head_repository"]["id"].as_u64()==Some(1448233472)&&matches!(x["event"].as_str(),Some("push"|"workflow_dispatch"))).max_by_key(|x|x["id"].as_u64().unwrap_or(0)).ok_or("Required source CI not found")?;
    if r["status"]!="completed"||r["conclusion"]!="success"{return fail(format!("Required CI did not pass: {path}"));}
    Ok(r)
}
fn verify_jobs(v:&Value,sha:&str,attempt:u64,names:&[&str])->Result<()>{
    let jobs=page(v,"jobs")?;
    for name in names{
        if jobs.iter().filter(|j|j["name"]==*name&&j["head_sha"]==sha&&j["run_attempt"]==attempt&&j["status"]=="completed"&&j["conclusion"]=="success").count()!=1{
            if *name=="xlsx-resource"{
                return fail("Required Windows release security job did not pass: xlsx-resource. In GitHub Actions, run Native dependency security audit for this commit and wait for it to pass before packaging.");
            }
            return fail(format!("Required CI job did not pass: {name}"));
        }
    }
    Ok(())
}
pub fn full_dependency_audit(repo:&Path,scratch:&Path,source:&Path)->Result<()>{
    let python=python_tools::prepare(repo,scratch,true)?;
    // Approved metadata was checked by the native preflight; keep the
    // independent hash-locked vulnerability auditor on the staged inventory.
    let site=source.join("runtime/Lib/site-packages");
    let cache=repo.join("release/packaging-tools/auditor-wheel-cache");
    std::fs::create_dir_all(&cache)?;super::archive::directory(&cache)?;
    run(Command::new(&python).current_dir(scratch).args(["-I","-B"])
        .arg(repo.join("scripts/run-locked-auditor.py")).arg("--site-packages").arg(&site).arg("--wheel-cache").arg(&cache))
}
#[cfg(test)]
mod tests{
    use super::*;use serde_json::json;
    #[test]fn default_approval_requires_registered_matching_digest(){
        let digest="a".repeat(64);
        let mut r=json!({"schemaVersion":1,"purpose":"REGISTER_INDEPENDENTLY_REVIEWED_RUNTIME_FOR_PORTABLE_ACCEPTANCE","manifestSha256":digest,"registeredRuntime":{"artifactId":"1","manifestSha256":digest}});
        assert_eq!(registered_digest(&r).unwrap(),digest);
        r["registeredRuntime"]["manifestSha256"]=json!("b".repeat(64));
        assert!(registered_digest(&r).is_err());
        assert!(complete_pair(vec![Some("path".into()),None]).is_none());
        assert!(complete_pair(vec![None,Some("hash".into())]).is_none());
        assert_eq!(complete_pair(vec![Some("path".into()),Some("hash".into())]).unwrap(),(PathBuf::from("path"),"hash".into()));
    }
    #[test]fn reviewed_update_baseline_requires_exact_independent_digest(){
        let scratch=crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let mut hashes=std::collections::BTreeMap::new();
        for path in super::super::archive::required(){
            hashes.insert(path,super::super::archive::hash_bytes(b"fixture"));
        }
        let primary="a".repeat(64);
        let fp="b".repeat(64);
        let legacy=super::super::archive::hash_bytes(&super::super::archive::inventory_bytes(hashes.clone()).unwrap());
        let review=json!({"reviewedUpdateBaseline":{"purpose":"UPDATE_REFERENCE_ONLY","comparedToManifestSha256":primary,"ocrFingerprint":fp,"manifestSha256":legacy}});
        assert_eq!(reviewed_update_digest(&review,&primary,&fp).unwrap(),Some(legacy.clone()));
        assert!(reviewed_update_digest(&review,&primary,"different").unwrap().is_none());
        assert!(reviewed_update_digest(&review,"different",&fp).is_err());
        assert!(approved_baseline(&scratch.0,&hashes,&[primary.clone()]).is_err());
        assert!(approved_baseline(&scratch.0,&hashes,&[primary.clone(),legacy.clone()]).is_ok());
        assert!(approved_baseline(&scratch.0,&hashes,&[primary.clone(),legacy.clone()]).is_ok());
        hashes.insert("runtime/python.exe".into(),super::super::archive::hash_bytes(b"changed"));
        assert!(approved_baseline(&scratch.0,&hashes,&[primary,legacy]).is_err());
    }
    #[test]fn source_ci_rejects_stale_or_failed_latest(){
        let run=|id,status:&str,sha:&str|json!({"id":id,"path":"p","head_sha":sha,"head_repository":{"id":1448233472,"full_name":"ThunderStrikerKR/Asterism"},"event":"push","status":"completed","conclusion":status});
        assert!(select_run(&json!({"total_count":2,"workflow_runs":[run(1,"success","a"),run(2,"failure","a")]}),"a","p").is_err());
        assert!(select_run(&json!({"total_count":1,"workflow_runs":[run(1,"success","b")]}),"a","p").is_err());
        assert!(select_run(&json!({"total_count":1,"workflow_runs":[run(1,"success","a")]}),"a","p").is_ok());
        let mut other=run(1,"success","a");
        other["head_repository"]["id"]=json!(1448233473);
        assert!(select_run(&json!({"total_count":1,"workflow_runs":[other]}),"a","p").is_err());
    }
    #[test]fn approval_scope_is_atomic_and_lazy(){
        let pair=||Ok(vec![Some("user-path".into()),Some("user-hash".into())]);
        assert_eq!(resolve_scope(vec![None,None],pair).unwrap(),vec!["user-path","user-hash"]);
        assert_eq!(resolve_scope(vec![Some("process-path".into()),Some("process-hash".into())],||panic!("user lookup not needed")).unwrap(),vec!["process-path","process-hash"]);
        assert!(resolve_scope(vec![Some("process-path".into()),None],||panic!("must not mix scopes")).is_err());
        assert!(resolve_scope(vec![None,None],||Ok(vec![None,Some("user-hash".into())])).is_err());
    }
    #[cfg(windows)]
    #[test]fn missing_user_registry_value_is_not_an_error(){
        let name=format!("BANDO_PACKAGING_SYNTHETIC_MISSING_{}",uuid::Uuid::new_v4().simple());
        assert!(user_value(&name).unwrap().is_none());
    }
    #[test]fn release_requires_xlsx_success_even_when_the_workflow_passed(){
        let mut jobs=json!({"total_count":1,"jobs":[
            {"name":"xlsx-resource","head_sha":"candidate","run_attempt":1,"status":"completed","conclusion":"skipped"}
        ]});
        let required=["xlsx-resource"];
        assert!(verify_jobs(&jobs,"candidate",1,&required).is_err());
        jobs["jobs"][0]["conclusion"]=json!("success");
        assert!(verify_jobs(&jobs,"candidate",1,&required).is_ok());
        assert!(verify_jobs(&jobs,"different",1,&required).is_err());
    }
    #[test]fn release_requires_license_server_job_on_exact_commit_and_attempt(){
        let server="rust (crates/asterism-license-server)";
        let build_jobs=|| REQUIRED_DEPENDENCY_JOBS.iter().map(|name|json!({
            "name":name,"head_sha":"candidate","run_attempt":2,"status":"completed","conclusion":"success"
        })).collect::<Vec<_>>();
        let jobs=build_jobs();
        let evidence=|jobs:Vec<Value>|json!({"total_count":jobs.len(),"jobs":jobs});
        let index=jobs.iter().position(|job|job["name"]==server).expect("license-server gate must be explicit");
        assert!(verify_jobs(&evidence(jobs.clone()),"candidate",2,REQUIRED_DEPENDENCY_JOBS).is_ok());
        let mut missing=jobs.clone();missing.remove(index);
        assert!(verify_jobs(&evidence(missing),"candidate",2,REQUIRED_DEPENDENCY_JOBS).is_err());
        for (field,value) in [("conclusion",json!("skipped")),("conclusion",json!("failure")),("head_sha",json!("other")),("run_attempt",json!(1))] {
            let mut altered=jobs.clone();altered[index][field]=value;
            assert!(verify_jobs(&evidence(altered),"candidate",2,REQUIRED_DEPENDENCY_JOBS).is_err());
        }
    }
    #[test]fn jobs_reject_wrong_attempt(){
        let j=json!({"total_count":1,"jobs":[{"name":"history","head_sha":"a","run_attempt":1,"status":"completed","conclusion":"success"}]});
        assert!(verify_jobs(&j,"a",1,&["history"]).is_ok());assert!(verify_jobs(&j,"a",2,&["history"]).is_err());
    }
}
