//! Shipment-scoped management notes for the order history screen.
//! Never write to a preview DB or bypass the native revision transaction.
use crate::gateway;
use chrono::Utc;
use rusqlite::OpenFlags;
use serde_json::{json,Value};

pub fn writable()->bool{
    // This is shipment workflow metadata: use the existing authorized
    // operational shipment writer permission, not Settings or a new DB.
    crate::business_state::authorized_business_write_path().is_ok()
}

pub fn save(expected_revision:u64,shipment_id:&str,memo:&str)
    ->Result<Value,String>{
    if !writable(){
        return Err("발송 건 사용자 메모 저장 권한 또는 업무 DB 연결이 없습니다.".into());
    }
    if shipment_id.trim().is_empty(){
        return Err("사용자 메모를 저장할 발송 건을 확인하세요.".into());
    }
    let memo=memo.trim();
    if memo.chars().count()>2_000{
        return Err("사용자 메모는 2,000자 이내로 작성하세요.".into());
    }
    let mut conn=crate::business_state::open_bound_business_connection(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.execute_batch("PRAGMA foreign_keys=ON;")
        .map_err(|e|e.to_string())?;
    let mut expected_updated_at=None;
    let committed=bando_data_access::update_v2_snapshot_if_changed(
        &mut conn,expected_revision,true,|before|{
            let mut next=before.clone();
            let shipments=next["workflow"]["shipments"].as_array_mut()
                .ok_or("발송 건 목록을 확인할 수 없습니다.")?;
            let shipment=shipments.iter_mut()
                .find(|item|item["id"].as_str()==Some(shipment_id))
                .ok_or("발송 건이 변경되거나 삭제되었습니다.")?;
            if shipment["legacyArchived"]==true{
                return Err("보관 처리된 발송 건은 변경할 수 없습니다.".into());
            }
            if shipment["managementMemo"].as_str().unwrap_or("")==memo{
                return Ok(None);
            }
            let updated_at=Utc::now().to_rfc3339();
            shipment["managementMemo"]=json!(memo);
            shipment["managementMemoUpdatedAt"]=json!(updated_at);
            gateway::rules::execute("validate_workflow",
                json!({"state":&next,"before":before}))?;
            expected_updated_at=Some(updated_at);
            Ok(Some(next))
        }
    )?;
    let saved_revision=committed["revision"].as_u64()
        .ok_or("사용자 메모 저장 후 리비전을 확인할 수 없습니다.")?;
    let stored=committed["workflow"]["shipments"].as_array()
        .and_then(|ships|ships.iter().find(|item|
            item["id"].as_str()==Some(shipment_id)))
        .ok_or("저장 후 발송 건을 확인하지 못했습니다.")?;
    if stored["managementMemo"].as_str().unwrap_or("")!=memo ||
       expected_updated_at.as_deref().is_some_and(|at|
           stored["managementMemoUpdatedAt"].as_str()!=Some(at)){
        return Err("저장 후 사용자 메모와 갱신시각을 확인하지 못했습니다. 목록을 새로고침하세요.".into());
    }
    Ok(json!({
        "revision":saved_revision,"shipmentId":shipment_id,
        "memo":memo,"updatedAt":stored["managementMemoUpdatedAt"]
    }))
}

/// A driver contact is separate from carrier tracking and the recipient.
pub(crate) fn valid_quick_phone(phone:&str)->bool{gateway::rules::valid_quick_phone(phone)}
pub(crate) fn save_quick_phone(expected_revision:u64,shipment_id:&str,phone:&str)->Result<Value,String>{
    if !writable(){return Err("기사 연락처 저장 권한 또는 업무 DB 연결이 없습니다.".into());}
    let phone=phone.trim();
    if !valid_quick_phone(phone){return Err("기사 연락처를 확인하세요.".into());}
    let mut conn=crate::business_state::open_bound_business_connection(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.execute_batch("PRAGMA foreign_keys=ON;").map_err(|e|e.to_string())?;
    save_quick_phone_on_connection(&mut conn,expected_revision,shipment_id,phone)
}
fn save_quick_phone_on_connection(conn:&mut rusqlite::Connection,expected_revision:u64,shipment_id:&str,phone:&str)->Result<Value,String>{
    let committed=bando_data_access::update_v2_snapshot_if_changed(conn,expected_revision,true,|before|{
        let now=Utc::now().to_rfc3339();
        let result=gateway::rules::execute("apply_workflow_action",json!({
            "state":before,"action":"save_quick_driver_phone","shipmentId":shipment_id,"phone":phone,
            "now":now,"eventId":uuid::Uuid::new_v4().to_string(),"actor":before["settings"]["operatorName"]
        }))?;
        if result["unchanged"]==true{return Ok(None);}
        let next=result["state"].clone();
        gateway::rules::execute("validate_workflow",json!({"state":&next,"before":before}))?;
        Ok(Some(next))
    })?;
    let ship=committed["workflow"]["shipments"].as_array().and_then(|ss|ss.iter().find(|s|s["id"].as_str()==Some(shipment_id))).ok_or("저장 후 배송 건 확인 실패")?;
    if ship["quickDriverPhone"].as_str()!=Some(phone){return Err("저장 후 기사 연락처 확인 실패".into());}
    Ok(json!({"revision":committed["revision"],"shipmentId":shipment_id,"phone":phone,"updatedAt":ship["quickDriverPhoneUpdatedAt"]}))
}

#[cfg(test)]
mod quick_phone_tests{
    use super::*;
    #[test]
    fn driver_phone_roundtrip_and_change_keep_other_shipment_data(){
        for (code,expected) in [("010",25000),("020",0)]{verify_quick_roundtrip(code,expected);}
    }
    fn verify_quick_roundtrip(code:&str,expected:i64){
        let root=std::env::temp_dir().join(format!("bando-quick-phone-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup{fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
        let _cleanup=Cleanup(root.clone());
        let path=root.join("synthetic.sqlite");
        let mut conn=rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(include_str!("test_workspace_schema.sql")).unwrap();
        let client=json!({"id":"c","name":"합성 거래처","tier":"wholesale","payment":"POSTPAID","overrides":{}});
        let recipient=json!({"id":"r","name":"합성 수취인","address":"서울 종로구 10","phone":"010-0000-0000","quickDelivery":true,
            "freightCode":code,"shippingCharges":{"FACTORY":25000},"items":[{"id":"i","origin":"FACTORY","quantity":1,"unitPrice":10000}]});
        let mut state=json!({"revision":7,"products":[],"clients":[client.clone()],"aliases":[],"queue":[],"exports":[],"factoryReplies":[],
            "settings":{"accounts":[]},"orders":[{"id":"o","clientId":"c","clientSnapshot":client,"orderType":"AGENCY","raw":"합성",
                "createdAt":"2026-12-03T00:00:00Z","confirmedAt":"2026-12-03T00:00:00Z","recipients":[recipient.clone()]}],
            "workflow":{"sources":[{"id":"src","orderId":"o"}],"groups":[{"id":"g","sourceId":"src","dealerId":"c"}],
                "shipments":[{"id":"s","sourceId":"src","groupId":"g","orderId":"o","recipientId":"r","step":4,"transferred":true,
                    "charges":{"FACTORY":25000},"quickSnapshot":{"recipient":recipient,"freightCode":code,"shipping":expected,"total":10000+expected},
                    "tracking":{},"actualFreight":{}}],"queue":[],"events":[],"payments":[],"confirmations":[],"deliveries":[],"changeRequests":[]}});
        let tx=conn.transaction().unwrap();
        bando_data_access::store_v2_relational(&tx,&state).unwrap();
        tx.execute("INSERT INTO order_index(id,client_id,created_at,confirmed_at,status) VALUES ('o','c','2026-12-03T00:00:00Z','2026-12-03T00:00:00Z','REVIEW')",[]).unwrap();
        for key in ["products","clients","orders"]{state.as_object_mut().unwrap().remove(key);}
        tx.execute("INSERT INTO app_state VALUES(1,?1)",[state.to_string()]).unwrap();
        tx.commit().unwrap();
        // Drive the same history projection that supplies the actual
        // delivery-copy button and popup, from the persisted shipment data.
        let copy_display=|state:&Value|{
            let projected=gateway::rules::execute("list_order_history_view",json!({
                "state":state,"query":"","dateFrom":"2026-12-03","dateTo":"2026-12-03",
                "dateBasis":"RECEPTION","trackingOrder":[]
            })).expect("native history view for the saved order");
            let row=projected.as_array().unwrap().iter().find(|r|r["order"]["id"]=="o")
                .expect("saved order is visible in history");
            row["display"].clone()
        };
        let before=bando_data_access::read_v2_snapshot(&conn).unwrap();
        let pending=copy_display(&before);
        assert_eq!(pending["trackingCopyReady"],false);
        assert_eq!(pending["trackingCopyEntries"],json!([
            {"label":"합성 수취인 퀵배송 기사 미등록","message":""}
        ]));
        let first=save_quick_phone_on_connection(&mut conn,7,"s","010-0000-0001").unwrap();
        assert_eq!(first["revision"],8);
        drop(conn);
        let mut conn=rusqlite::Connection::open(&path).unwrap();
        let registered=bando_data_access::read_v2_snapshot(&conn).unwrap();
        assert_eq!(registered["workflow"]["shipments"][0]["quickDriverPhone"],"010-0000-0001");
        let first_copy=copy_display(&registered);
        assert_eq!(first_copy["trackingCopyReady"],true);
        assert_eq!(first_copy["trackingMessage"],"합성 수취인 퀵배송 010-0000-0001");
        assert_eq!(first_copy["trackingCopyEntries"],json!([
            {"label":"합성 수취인 퀵배송 010-0000-0001","message":"합성 수취인 퀵배송 010-0000-0001"}
        ]));
        assert_eq!(registered["workflow"]["shipments"][0]["actualFreight"]["FACTORY"],expected);
        assert_eq!(registered["workflow"]["events"].as_array().unwrap().len(),1);
        assert!(save_quick_phone_on_connection(&mut conn,7,"s","010-0000-0002").is_err());
        let second=save_quick_phone_on_connection(&mut conn,8,"s","010-0000-0002").unwrap();
        assert_eq!(second["revision"],9);
        assert_eq!(save_quick_phone_on_connection(&mut conn,9,"s","010-0000-0002").unwrap()["revision"],9);
        drop(conn);
        let conn=rusqlite::Connection::open(&path).unwrap();
        let after=bando_data_access::read_v2_snapshot(&conn).unwrap();
        assert_eq!(after["workflow"]["shipments"][0]["quickDriverPhone"],"010-0000-0002");
        let changed_copy=copy_display(&after);
        assert_eq!(changed_copy["trackingCopyReady"],true);
        assert_eq!(changed_copy["trackingMessage"],"합성 수취인 퀵배송 010-0000-0002");
        assert_eq!(changed_copy["trackingCopyEntries"],json!([
            {"label":"합성 수취인 퀵배송 010-0000-0002","message":"합성 수취인 퀵배송 010-0000-0002"}
        ]));
        assert!(!changed_copy["trackingMessage"].as_str().unwrap().contains("010-0000-0000"),
            "recipient phone must not be copied as the driver's contact");
        assert_eq!(after["orders"],before["orders"]);
        for key in ["queue","payments","confirmations","deliveries"]{assert_eq!(after["workflow"][key],before["workflow"][key]);}
        for key in ["tracking","charges","quickSnapshot"]{assert_eq!(after["workflow"]["shipments"][0][key],before["workflow"]["shipments"][0][key]);}
        assert_eq!(after["workflow"]["shipments"][0]["actualFreight"],registered["workflow"]["shipments"][0]["actualFreight"]);
        assert_eq!(after["workflow"]["events"],registered["workflow"]["events"]);
    }
    #[test]
    fn driver_phone_accepts_mobile_not_tracking_or_blank(){
        assert!(valid_quick_phone("010-1234-5678"));
        assert!(valid_quick_phone("01012345678"));
        assert!(!valid_quick_phone(""));
        assert!(!valid_quick_phone("123456789012"));
        assert!(!valid_quick_phone("010-abc-5678"));
    }
}
