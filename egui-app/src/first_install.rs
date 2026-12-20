//! Explicit fresh installation for the FULL 반도 deployment only.
use super::{plain_entry,tauri_database_path,test_workspace_init};
use serde_json::{json,Value};
use std::{fs,io,path::Path};

const PROFILE:&str="bandostand-v1";
const APP_DIRECTORY:&str="com.bandostand.bandohub.tauri";

fn require_full_profile(package:&Value)->Result<(),String>{
    if package["packageType"]!="full" || package["firstInstallProfile"]!=PROFILE{
        return Err("반도 신규 데이터 설치는 전체 패키지에서만 사용할 수 있습니다.".into());
    }
    Ok(())
}

fn bando_seed()->Result<Value,String>{
    use bando_data_access::native_rules::sales_channel_policy::LEGACY_TEMPLATES;
    let mut state=test_workspace_init::bundled_seed()?;
    let existing=&state["settings"]["salesChannels"];
    if !existing.is_null()&&!existing.as_array().is_some_and(Vec::is_empty){
        return Err("신규 데이터의 기본 판매 경로를 안전하게 구성할 수 없습니다.".into());
    }
    // Editable pending policies: deliberately no business, account, sender,
    // tariff or dispatch location until the operator supplies real references.
    let routes=LEGACY_TEMPLATES.iter().map(|&(key,name)|json!({
        "id":format!("{}{key}",super::BANDO_FIRST_INSTALL_ROUTE_PREFIX),"name":name,"platform":"발주서 접수",
        "active":false,"showInReception":false
    })).collect::<Vec<_>>();
    state["settings"]["salesChannels"]=json!(routes);
    Ok(state)
}

fn unopened_namespace(roaming:&Path)->Result<std::path::PathBuf,String>{
    // The parent is the actual (or deliberately isolated) roaming directory.
    // It must already exist and must not be a directory link or junction.
    plain_entry(roaming,true)?;
    let roaming=roaming.canonicalize().map_err(|e|e.to_string())?;
    let db_path=tauri_database_path(&roaming)?;
    let app=db_path.parent().ok_or("신규 데이터 폴더를 확인할 수 없습니다.")?;
    if app.file_name().and_then(|name|name.to_str())!=Some(APP_DIRECTORY){
        return Err("반도 배포판의 데이터 경로가 일치하지 않습니다.".into());
    }
    match fs::symlink_metadata(app){
        Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(db_path),
        Ok(_)=>Err("기존 데이터 폴더가 있습니다. 신규 설치로 덮어쓰지 않습니다. 기존 데이터나 백업을 확인해 주세요.".into()),
        Err(_)=>Err("기존 데이터 폴더의 사용 여부를 확인할 수 없습니다.".into()),
    }
}

fn publish_directory(source:&Path,target:&Path)->io::Result<()>{
    use std::os::windows::ffi::OsStrExt;
    let wide=|path:&Path|path.as_os_str().encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (source,target)=(wide(source),wide(target));
    // No replacement flag: even a concurrently created empty destination
    // directory is protected. Both paths share the verified roaming parent.
    if unsafe{windows_sys::Win32::Storage::FileSystem::MoveFileW(source.as_ptr(),target.as_ptr())}==0{
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn install_at(roaming:&Path,package:&Value)->Result<(),String>{
    require_full_profile(package)?;
    let db_path=unopened_namespace(roaming)?;
    let app=db_path.parent().ok_or("신규 데이터 폴더를 확인할 수 없습니다.")?;
    let parent=app.parent().ok_or("신규 데이터 상위 폴더를 확인할 수 없습니다.")?;
    let file=db_path.file_name().ok_or("신규 데이터 파일명을 확인할 수 없습니다.")?;
    let staging=parent.join(format!("bando-first-install-{}",uuid::Uuid::new_v4()));
    fs::create_dir(&staging).map_err(|e|e.to_string())?;
    let staged_db=staging.join(file);
    let result=(||{
        test_workspace_init::initialize_from_seed(&staged_db,bando_seed()?)?;
        publish_directory(&staging,app).map_err(|e|e.to_string())
    })();
    if result.is_err(){
        // Only artifacts from this invocation. Never remove the app directory,
        // nor recursively remove unrecognized files from staging.
        let _=fs::remove_file(staged_db);
        let _=fs::remove_dir(staging);
    }
    result
}

pub(crate) fn initialize_bando_first_install()->Result<(),String>{
    if cfg!(debug_assertions)||
        std::env::var("BANDO_EGUI_DEVELOPER_TEST").ok().as_deref()==Some("1")||
        std::env::var("BANDO_HUB_GATEWAY").ok().is_some_and(|v|!v.trim().eq_ignore_ascii_case("local"))||
        ["BANDO_EGUI_BUSINESS_DB","BANDO_EGUI_CLIENT_INDEX"].into_iter()
            .any(|name|std::env::var_os(name).is_some_and(|v|!v.is_empty())){
        return Err("신규 데이터 설치는 데이터 경로를 별도로 지정하지 않은 반도 전체 패키지에서 실행해 주세요.".into());
    }
    let exe=std::env::current_exe().map_err(|e|e.to_string())?;
    let manifest=exe.parent().ok_or("설치 패키지 폴더를 확인할 수 없습니다.")?.join("build-info.json");
    plain_entry(&manifest,false)?;
    let package:Value=serde_json::from_slice(&fs::read(&manifest).map_err(|e|e.to_string())?)
        .map_err(|_|"전체 설치 패키지 정보를 읽을 수 없습니다.")?;
    require_full_profile(&package)?;
    let roaming=std::env::var_os("APPDATA").map(std::path::PathBuf::from)
        .ok_or("신규 데이터 폴더를 확인할 수 없습니다.")?;
    unopened_namespace(&roaming)?;
    let answer=rfd::MessageDialog::new().set_title(format!("{} 신규 데이터 설치", crate::APP_DISPLAY_NAME))
        .set_description("이 PC에 반도 업무 데이터를 새로 설치할까요? 기존 데이터 복구나 업데이트에는 사용하지 마세요.")
        .set_buttons(rfd::MessageButtons::YesNo).show();
    if answer!=rfd::MessageDialogResult::Yes{return Ok(());}
    install_at(&roaming,&package)?;
    rfd::MessageDialog::new().set_title(format!("{} 신규 데이터 설치", crate::APP_DISPLAY_NAME))
        .set_description("기본 판매 경로 3개를 준비했습니다. 별무리를 실행한 뒤 설정에서 사업자와 필요한 정보를 연결하고 사용을 시작하세요.")
        .show();
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    use bando_data_access::native_rules::sales_channel_policy::{
        current_legacy_template_policy,pending_legacy_intake_route,LEGACY_TEMPLATES
    };

    fn roaming()->std::path::PathBuf{
        let path=std::env::temp_dir().join(format!("bando-first-install-test-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        path
    }
    fn full()->Value{json!({"packageType":"full","firstInstallProfile":PROFILE})}

    #[test]
    fn real_fresh_bando_database_reopens_with_three_editable_pending_routes(){
        let roaming=roaming();
        let path=tauri_database_path(&roaming).unwrap();
        install_at(&roaming,&full()).unwrap();
        // Read exactly the standard file, after the writer and hardlink
        // sources are closed, via the same v2 authority used by the app.
        super::super::validate_existing_operating_db(&path).unwrap();
        let read=bando_data_access::backup_service::read_backup(&path).unwrap();
        let state=bando_data_access::read_v2_snapshot(&read).unwrap();
        drop(read);
        assert_eq!(state["settings"]["legacySalesRoutesMigrated"],true);
        assert!(state["orders"].as_array().unwrap().is_empty());
        assert_eq!(state["settings"]["accounts"],json!([]));
        let routes=state["settings"]["salesChannels"].as_array().unwrap();
        assert_eq!(routes.len(),3);
        for (row,(key,name)) in routes.iter().zip(LEGACY_TEMPLATES){
            assert_eq!(row["name"],name);
            assert_eq!(row["active"],false);
            assert!(row.get("businessId").is_none()&&row.get("senderId").is_none()&&
                row.get("defaultDispatchLocationId").is_none()&&row.get("accountId").is_none());
            assert_eq!(super::super::bando_first_install_template(row),Some(key));
            assert_eq!(pending_legacy_intake_route(row),None,"fresh defaults are not migrations");
            assert!(current_legacy_template_policy(key).unwrap().to_value().is_ok(),
                "settings editor can resolve its approved template");
        }
        assert!(crate::intake_routes(&state).is_empty(),"inactive setup defaults must not create intake buttons");
        let ordinary_seed=test_workspace_init::bundled_seed().unwrap();
        assert_eq!(bando_data_access::legacy_directory_upgrade_needed(&state["settings"]),
            bando_data_access::legacy_directory_upgrade_needed(&ordinary_seed["settings"]),
            "fresh presets must not add legacy migration admission to the bundled seed");
        let before=fs::read(&path).unwrap();
        assert!(install_at(&roaming,&full()).is_err());
        assert_eq!(fs::read(&path).unwrap(),before);
        fs::remove_file(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
        fs::remove_dir(roaming).unwrap();
    }

    #[test]
    fn bando_setup_rejects_update_other_profile_and_evidence_of_existing_workspace(){
        let roaming=roaming();
        let path=tauri_database_path(&roaming).unwrap();
        for package in [json!({"packageType":"update","firstInstallProfile":PROFILE}),
            json!({"packageType":"full"}),json!({"packageType":"full","firstInstallProfile":"other"})]{
            assert!(install_at(&roaming,&package).is_err());
            assert!(!path.parent().unwrap().exists());
        }
        let app=path.parent().unwrap();
        fs::create_dir(app).unwrap();
        let evidence=app.join("existing-backup.sqlite");
        fs::write(&evidence,b"preserve exactly").unwrap();
        assert!(install_at(&roaming,&full()).is_err());
        assert!(!path.exists());
        assert_eq!(fs::read(&evidence).unwrap(),b"preserve exactly");
        fs::remove_file(evidence).unwrap();
        fs::remove_dir(app).unwrap();
        fs::remove_dir(roaming).unwrap();
    }
}
