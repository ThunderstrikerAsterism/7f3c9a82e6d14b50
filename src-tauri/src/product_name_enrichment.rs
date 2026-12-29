//! One-time, conservative catalog name enrichment for independent sale units.
//! The mapping records the pre-update stock name and exact price-record ID.
//! The branded prefix alone is removed from active employee-edited names;
//! all other wording, order snapshots, prices and records remain untouched.
use super::*;
use serde_json::Value;

pub(super) fn apply_to_state(state: &mut Value) -> Result<usize, String> {
    bando_data_access::legacy_host_recovery::enrich_product_names(state)
}

pub(super) fn apply(conn: &mut Connection, base: &Path) -> Result<usize, String> {
    let mut state = get_snapshot(conn)?;
    let revision = state["revision"].as_u64()
        .ok_or("상품명 갱신 전 데이터 리비전을 확인할 수 없습니다.")?;
    let changed = apply_to_state(&mut state)?;
    if changed == 0 { return Ok(0); }
    // Already-relational installations need their own verified safety backup.
    // Legacy 303->360 migrations enrich names *inside their prior migration*
    // and thus do not create a second backup or bump revision twice.
    backup_manager::manual_backup(conn, base)?;
    write_snapshot(conn, state, revision, false)?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn changes_exact_old_names_but_not_employee_names_or_prices() {
        let salt = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!(
            "bando-name-enrichment-{}-{salt}", std::process::id()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let path = base.join("state.sqlite");
        let mut db = initialize_database(&path).unwrap();
        let mut before = get_snapshot(&db).unwrap();
        let first = before["products"].as_array().unwrap().iter()
            .position(|p| p["id"] == "bando-site-312").unwrap();
        let second = before["products"].as_array().unwrap().iter()
            .position(|p| p["id"] == "bando-site-300").unwrap();
        let original_price = before["products"][first]["variants"].clone();
        before["products"][first]["name"] = json!("BD 777");
        before["products"][second]["name"] = json!("작업자 직접 지정 이름");
        let before_orders = before["orders"].clone();
        let before_clients = before["clients"].clone();
        let expected_revision = before["revision"].as_u64().unwrap();
        write_snapshot(&mut db, before, expected_revision, false).unwrap();
        assert_eq!(apply(&mut db, &base).unwrap(), 1);
        let after = get_snapshot(&db).unwrap();
        assert_eq!(after["products"][first]["name"], "BD 777 / 고정형 보면대");
        assert_eq!(after["products"][second]["name"], "작업자 직접 지정 이름");
        assert_eq!(after["products"][first]["variants"], original_price);
        assert_eq!(after["orders"], before_orders);
        assert_eq!(after["clients"], before_clients);
        assert_eq!(apply(&mut db, &base).unwrap(), 0);
        assert_eq!(backup_manager::list_backups(&base).unwrap().len(), 1);
        drop(db);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn stored_official_branded_names_migrate_to_curated_names_without_changing_business_data() {
        let salt = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!(
            "bando-original-title-migration-{}-{salt}", std::process::id()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let mut db = initialize_database(&base.join("state.sqlite")).unwrap();
        let mut state = get_snapshot(&db).unwrap();
        let sites = ["246", "255", "254", "249"];
        let mut changed_ids = Vec::new();
        for product in state["products"].as_array_mut().unwrap() {
            if sites.iter().any(|site| product["siteId"].as_str() == Some(site)) {
                product["name"] = if product["siteId"] == "246" {
                    // A real screen used "자바라길이", while the reference
                    // contains "자바라 길이": both are the same source title.
                    json!("반도스탠드 BD Desk JS-3 Black 검정 (자바라길이 43cm)")
                } else {
                    product["originalName"].clone()
                };
                changed_ids.push(product["id"].as_str().unwrap().to_string());
            }
            // Staff-added wording remains, while the unwanted prefix alone is removed.
            if product["siteId"] == "310" {
                product["name"] = json!(
                    "반도스탠드 BD Desk JS-4 Black 검정 / 작업자 직접 수정"
                );
            }
            // Even if the employee set the name back to the original, a recorded
            // manual name edit is authoritative over automatic cleanup.
            if product["siteId"] == "245" {
                product["name"] = product["originalName"].clone();
                product["priceHistory"] = json!([{
                    "field": "name", "source": "MANUAL",
                    "before": "작업자 기록 이전 이름", "after": "공식 이름",
                    "at": "2026-11-09T00:00:00+09:00"
                }]);
            }
        }
        assert_eq!(changed_ids.len(), sites.len());
        let prior = state.clone();
        let revision = state["revision"].as_u64().unwrap();
        write_snapshot(&mut db, state, revision, false).unwrap();

        assert_eq!(apply(&mut db, &base).unwrap(), 6);
        let after = get_snapshot(&db).unwrap();
        let by_site = |site: &str| -> Value {
            after["products"].as_array().unwrap().iter()
                .find(|p| p["siteId"].as_str() == Some(site)).unwrap().clone()
        };
        assert_eq!(by_site("246")["name"], "BD Desk JS-3 / 블랙 / 자바라 길이 43cm");
        assert_eq!(by_site("255")["name"], "BD Desk JS-3 / 실버 / 자바라 길이 43cm");
        assert_eq!(by_site("254")["name"], "BD Desk JS-2 / 실버 / 자바라 길이 35cm");
        assert_eq!(by_site("249")["name"], "BD Desk TS-3 / 실버 / Bar 길이 32cm");
        assert_eq!(by_site("310")["name"],
            "BD Desk JS-4 Black 검정 / 작업자 직접 수정");
        assert_eq!(by_site("245")["name"],
            "BD Desk JS-2 Black 검정 (자바라 길이 35cm)");

        for (before, after_product) in prior["products"].as_array().unwrap()
            .iter().zip(after["products"].as_array().unwrap())
        {
            assert_eq!(before["id"], after_product["id"]);
            assert_eq!(before["originalName"], after_product["originalName"]);
            assert_eq!(before["variants"], after_product["variants"]);
            assert_eq!(before["subtitle"], after_product["subtitle"]);
            assert_eq!(before["priceHistory"], after_product["priceHistory"]);
        }
        assert_eq!(after["orders"], prior["orders"]);
        assert_eq!(after["clients"], prior["clients"]);
        assert_eq!(after["aliases"], prior["aliases"]);
        assert_eq!(apply(&mut db, &base).unwrap(), 0);
        assert_eq!(backup_manager::list_backups(&base).unwrap().len(), 1);
        drop(db);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn metadata_mismatch_and_manual_suffix_still_remove_prefix_only() {
        let catalog: Value = serde_json::from_str(include_str!(
            "../../crates/bando-data-access/resources/state-seed.json"
        )).unwrap();
        let mut legacy = catalog.clone();
        let target = legacy["products"].as_array_mut().unwrap().iter_mut()
            .find(|p| p["siteId"] == "246").unwrap();
        let original_price = target["variants"].clone();
        let original_name = target["originalName"].clone();
        target["name"] = json!(
            "반도스탠드 BD Desk JS-3 Black 검정 (자바라 길이 43cm) / 작업자 별도 메모"
        );
        target["siteCode"] = Value::Null; // Old database has incomplete optional metadata.
        target["priceHistory"] = json!([{"field":"name","source":"MANUAL"}]);
        let before = target.clone();
        assert_eq!(apply_to_state(&mut legacy).unwrap(), 1);
        let updated = legacy["products"].as_array().unwrap().iter()
            .find(|p| p["siteId"] == "246").unwrap();
        assert_eq!(
            updated["name"],
            "BD Desk JS-3 Black 검정 (자바라 길이 43cm) / 작업자 별도 메모"
        );
        assert_eq!(updated["originalName"], original_name);
        assert_eq!(updated["variants"], original_price);
        assert_eq!(updated["siteCode"], before["siteCode"]);
        assert_eq!(updated["priceHistory"], before["priceHistory"]);
        assert_eq!(apply_to_state(&mut legacy).unwrap(), 0);
    }

    #[test]
    fn missing_site_metadata_does_not_block_curated_name_when_official_title_matches() {
        let catalog: Value = serde_json::from_str(include_str!(
            "../../crates/bando-data-access/resources/state-seed.json"
        )).unwrap();
        let mut legacy = catalog.clone();
        let target = legacy["products"].as_array_mut().unwrap().iter_mut()
            .find(|p| p["siteId"] == "255").unwrap();
        target["name"] = target["originalName"].clone();
        target["siteCode"] = Value::Null;
        assert_eq!(apply_to_state(&mut legacy).unwrap(), 1);
        let updated = legacy["products"].as_array().unwrap().iter()
            .find(|p| p["siteId"] == "255").unwrap();
        assert_eq!(updated["name"], "BD Desk JS-3 / 실버 / 자바라 길이 43cm");
        assert_eq!(updated["siteCode"], Value::Null);
        assert_eq!(apply_to_state(&mut legacy).unwrap(), 0);
    }

    #[test]
    fn full_legacy_site_titles_normalize_to_all_360_curated_independent_names() {
        let curated: Value = serde_json::from_str(include_str!(
            "../../crates/bando-data-access/resources/state-seed.json"
        )).unwrap();
        let mut outdated = curated.clone();
        let mut official = 0;
        for product in outdated["products"].as_array_mut().unwrap() {
            if product["supersededBy"].as_str().is_none()
                && product["originalName"].as_str().is_some_and(
                    |name| name.starts_with("반도스탠드 ")
                )
            {
                product["name"] = product["originalName"].clone();
                official += 1;
            }
        }
        // The other two source records are retained only for historical use.
        assert_eq!(official, 355);
        assert_eq!(apply_to_state(&mut outdated).unwrap(), official);
        assert_eq!(outdated["products"], curated["products"]);
        assert_eq!(apply_to_state(&mut outdated).unwrap(), 0);
    }

    #[test]
    fn actual_sqlite_reopens_old_desk_labels_and_duplicate_trays_without_data_loss() {
        let salt = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!(
            "bando-desk-tray-dedupe-{}-{salt}", std::process::id()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let mut db = initialize_database(&base.join("state.sqlite")).unwrap();
        let mut before = get_snapshot(&db).unwrap();
        let old_desk = [
            ("247", "BD Desk TS-1 / 미니형 마이크 스탠드"),
            ("248", "BD Desk TS-2 / 미니형 마이크 스탠드"),
            ("249", "BD Desk TS-3 / 미니형 마이크 스탠드"),
            ("250", "BD Desk IS-3 / 바 길이 26cm"),
            ("251", "BD Desk IS-2 / 바 길이 15cm"),
            ("252", "BD Desk IS-1 / 바 길이 10cm"),
        ];
        for product in before["products"].as_array_mut().unwrap() {
            for (site, old_name) in old_desk {
                if product["siteId"].as_str() == Some(site) {
                    product["name"] = json!(old_name);
                    if ["247", "248", "249"].contains(&site) {
                        product["subtitle"] = json!("길이 확인 필요");
                    }
                }
            }
            let id = product["id"].as_str().unwrap_or("").to_string();
            if id == "bando-site-77" || id == "bando-site-78" {
                product["active"] = json!(true);
                product.as_object_mut().unwrap().remove("supersededBy");
            }
            if id.starts_with("sku:bando-site-237:") {
                product["subtitle"] = json!("다크그린, 와인, 그레이 옵션");
            }
        }
        let prices = before["products"].as_array().unwrap().iter()
            .map(|p| p["variants"].clone()).collect::<Vec<_>>();
        let orders = before["orders"].clone();
        let clients = before["clients"].clone();
        let revision = before["revision"].as_u64().unwrap();
        write_snapshot(&mut db, before, revision, false).unwrap();

        assert_eq!(apply(&mut db, &base).unwrap(), 14);
        let after = get_snapshot(&db).unwrap();
        let products = after["products"].as_array().unwrap();
        assert_eq!(products.len(), 360);
        assert_eq!(products.iter().filter(|p| p["active"] != false
            && p["supersededBy"].as_str().is_none()
            && p["deletedAt"].as_str().is_none()).count(), 358);
        for (site, expected) in [
            ("247", "BD Desk TS-1 / 실버 / Bar 길이 15cm"),
            ("248", "BD Desk TS-2 / 실버 / Bar 길이 22cm"),
            ("249", "BD Desk TS-3 / 실버 / Bar 길이 32cm"),
            ("250", "BD Desk IS-3 / 블랙 / Bar 길이 26cm"),
            ("251", "BD Desk IS-2 / 블랙 / Bar 길이 15cm"),
            ("252", "BD Desk IS-1 / 블랙 / Bar 길이 10cm"),
        ] {
            let p = products.iter().find(|p| p["siteId"].as_str() == Some(site)).unwrap();
            assert_eq!(p["name"], expected);
            let specs: Value = serde_json::from_str(include_str!(
                "../../crates/bando-data-access/resources/microphone-stand-specifications-20261109.json"
            )).unwrap();
            let spec = specs["items"].as_array().unwrap().iter()
                .find(|row| row["siteId"].as_str() == Some(site)).unwrap();
            assert_eq!(p["subtitle"], spec["subtitle"]);
        }
        for (id, successor) in [
            ("bando-site-77", "sku:bando-site-237:bando-237-P00000JC000H"),
            ("bando-site-78", "sku:bando-site-237:bando-237-P00000JC000I"),
        ] {
            let duplicate = products.iter().find(|p| p["id"] == id).unwrap();
            assert_eq!(duplicate["active"], false);
            assert_eq!(duplicate["supersededBy"], successor);
            assert_eq!(duplicate["variants"][0]["retail"], 32000);
        }
        for p in products.iter().filter(|p| p["id"].as_str()
            .is_some_and(|id| id.starts_with("sku:bando-site-237:"))) {
            assert!(p["subtitle"].as_str().unwrap_or("").is_empty());
        }
        assert_eq!(prices, products.iter().map(|p| p["variants"].clone())
            .collect::<Vec<_>>());
        assert_eq!(after["orders"], orders);
        assert_eq!(after["clients"], clients);
        assert_eq!(apply(&mut db, &base).unwrap(), 0);
        assert_eq!(backup_manager::list_backups(&base).unwrap().len(), 1);
        drop(db);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn prior_floor_js_height_labels_upgrade_once_without_altering_prices_or_orders() {
        let salt = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!(
            "bando-floor-js-labels-{}-{salt}", std::process::id()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let mut db = initialize_database(&base.join("state.sqlite")).unwrap();
        let mut prior = get_snapshot(&db).unwrap();
        let models = [
            ("319", "35"),
            ("320", "43"),
            ("321", "60"),
        ];
        for p in prior["products"].as_array_mut().unwrap() {
            if let Some((_, length)) = models.iter().find(|(site,_)|
                p["siteId"].as_str() == Some(*site)
            ) {
                let model = p["siteId"].as_str().unwrap();
                let idx = match model {"319"=>"2","320"=>"3","321"=>"4",_=>unreachable!()};
                p["name"] = json!(format!(
                    "BD FloorJS-{idx}BK / 블랙 / 높이 {length}cm"
                ));
            }
        }
        let old = prior.clone();
        let rev = prior["revision"].as_u64().unwrap();
        write_snapshot(&mut db, prior, rev, false).unwrap();
        assert_eq!(apply(&mut db, &base).unwrap(), 3);
        let after = get_snapshot(&db).unwrap();
        for (site, length) in models {
            let original = old["products"].as_array().unwrap().iter()
                .find(|p| p["siteId"] == site).unwrap();
            let current = after["products"].as_array().unwrap().iter()
                .find(|p| p["siteId"] == site).unwrap();
            let idx = match site {"319"=>"2","320"=>"3","321"=>"4",_=>unreachable!()};
            assert_eq!(current["name"], format!(
                "BD FloorJS-{idx}BK / 블랙 / 자바라 길이 {length}cm"
            ));
            assert_eq!(current["variants"], original["variants"]);
            assert_eq!(current["originalName"], original["originalName"]);
            assert_eq!(current["subtitle"], original["subtitle"]);
        }
        assert_eq!(after["orders"], old["orders"]);
        assert_eq!(after["clients"], old["clients"]);
        assert_eq!(apply(&mut db, &base).unwrap(), 0);
        assert_eq!(backup_manager::list_backups(&base).unwrap().len(), 1);
        drop(db);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn employee_edited_floor_js_name_is_preserved() {
        let mut state: Value = serde_json::from_str(include_str!(
            "../../crates/bando-data-access/resources/state-seed.json"
        )).unwrap();
        let p = state["products"].as_array_mut().unwrap().iter_mut()
            .find(|p| p["siteId"] == "319").unwrap();
        p["name"] = json!("BD FloorJS-2BK / 작업자 직접 작성한 상품명");
        assert_eq!(apply_to_state(&mut state).unwrap(), 0);
        let p = state["products"].as_array().unwrap().iter()
            .find(|p| p["siteId"] == "319").unwrap();
        assert_eq!(p["name"], "BD FloorJS-2BK / 작업자 직접 작성한 상품명");
    }

    #[test]
    fn persisted_mighty_bright_names_upgrade_once_without_touching_price_or_original_title() {
        let salt = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!(
            "bando-led-correction-{}-{salt}", std::process::id()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let mut db = initialize_database(&base.join("state.sqlite")).unwrap();
        let mut prior = get_snapshot(&db).unwrap();
        let old_names = [
            ("229", "BD LED-2s / Mighty Bright Light"),
            ("301", "Mighty Bright LED-2W Wonderflex / 보면대등"),
            ("302", "Mighty Bright LED-3N Nuflex / 보면대등"),
        ];
        for p in prior["products"].as_array_mut().unwrap() {
            let site = p["siteId"].as_str().unwrap_or("").to_string();
            if let Some((_, old_name))=old_names.iter().find(|(id,_)| *id==site) {
                p["name"]=json!(old_name);
            }
            if site=="228" || site=="229" {
                p["subtitle"]=json!("Mighty Bright Light");
            }
        }
        let original = prior.clone();
        let rev = prior["revision"].as_u64().unwrap();
        write_snapshot(&mut db, prior, rev, false).unwrap();
        assert_eq!(apply(&mut db, &base).unwrap(), 5);
        let after=get_snapshot(&db).unwrap();
        let cases = [
            ("228", "BD LED-3 / Mighty Bright Light", 31000),
            ("229", "BD LED-2S / Mighty Bright Light", 31000),
            ("301", "BD LED-2W / Mighty Bright Wonderflex / 보면대등", 38000),
            ("302", "BD LED-3N / Mighty Bright Nuflex / 보면대등", 45000),
        ];
        for (site,name,price) in cases {
            let old=original["products"].as_array().unwrap().iter()
                .find(|p|p["siteId"].as_str()==Some(site)).unwrap();
            let updated=after["products"].as_array().unwrap().iter()
                .find(|p|p["siteId"].as_str()==Some(site)).unwrap();
            assert_eq!(updated["name"],name, "{site}");
            assert_eq!(updated["variants"],old["variants"], "{site}");
            assert_eq!(updated["variants"][0]["retail"],price,"{site}");
            assert_eq!(updated["originalName"],old["originalName"], "{site}");
            if site=="228" || site=="229" {
                assert!(updated["subtitle"].as_str().unwrap_or("").is_empty());
            } else {
                assert_eq!(updated["subtitle"],"건전지 및 어댑터 방식");
            }
        }
        assert_eq!(after["orders"],original["orders"]);
        assert_eq!(after["clients"],original["clients"]);
        assert_eq!(apply(&mut db,&base).unwrap(),0);
        assert_eq!(backup_manager::list_backups(&base).unwrap().len(),1);
        drop(db);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn employee_custom_mighty_bright_name_is_not_replaced() {
        let mut state: Value = serde_json::from_str(include_str!(
            "../../crates/bando-data-access/resources/state-seed.json"
        )).unwrap();
        let item=state["products"].as_array_mut().unwrap().iter_mut()
            .find(|p|p["siteId"]=="301").unwrap();
        item["name"]=json!("BD LED-2W / 작업자이 직접 수정한 상품명");
        assert_eq!(apply_to_state(&mut state).unwrap(),0);
        let updated=state["products"].as_array().unwrap().iter()
            .find(|p|p["siteId"]=="301").unwrap();
        assert_eq!(updated["name"],"BD LED-2W / 작업자이 직접 수정한 상품명");
    }

    #[test]
    fn curated_seed_names_are_idempotent_and_do_not_create_a_backup() {
        let salt = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!(
            "bando-new-seed-names-{}-{salt}", std::process::id()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let db = initialize_database(&base.join("state.sqlite")).unwrap();
        assert_eq!(get_snapshot(&db).unwrap()["products"].as_array().unwrap().len(), 360);
        drop(db);
        assert!(backup_manager::list_backups(&base).unwrap().is_empty());
        std::fs::remove_dir_all(base).unwrap();
    }
}
