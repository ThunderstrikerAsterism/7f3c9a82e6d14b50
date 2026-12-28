//! Read-only product-photo projection shared by catalog and reception views.
//! React sources: src/tauri-bridge.ts::safeImage and ProductManager/OrderItemEditor.
//! Image media is presentation only; catalog mutation and validation stay in Rust.
//! Never fetch arbitrary product URLs or infer an image from the model name.

use crate::ui_layout::geometry::SharedAllocationExt as _;
use std::{collections::HashMap,fs,path::{Path,PathBuf}};
use base64::{Engine as _,engine::general_purpose::STANDARD};
use eframe::egui::{self,Rect,TextureHandle,TextureOptions,Ui,Vec2};
use serde_json::Value;
use crate::{theme,typography};

const BUNDLED: &str = include_str!("../../src/tauri-product-images.json");
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_PIXELS: u64 = 16_777_216;

fn text<'a>(product:&'a Value,key:&str)->&'a str{
    product.get(key).and_then(Value::as_str).unwrap_or("")
}
fn embedded_data(value:&str)->Option<Vec<u8>>{
    let (mime,payload)=value.split_once(";base64,")?;
    if !matches!(mime,"data:image/jpeg"|"data:image/png"|"data:image/webp"){
        return None;
    }
    if payload.len()>MAX_IMAGE_BYTES*4/3+8 {return None;}
    let bytes=STANDARD.decode(payload).ok()?;
    (bytes.len()<=MAX_IMAGE_BYTES).then_some(bytes)
}
fn historical_filename(product:&Value)->Option<String>{
    let map:Value=serde_json::from_str(BUNDLED).ok()?;
    let source=product.get("siteId").filter(|v|!v.is_null())
        .or_else(||product.get("sourceProductId"))?;
    let id=source.as_str().map(str::to_owned)
        .or_else(||source.as_u64().map(|n|n.to_string()))?;
    let filename=map.get(id.as_str())?.as_str()?;
    // The file names come from our fixed, versioned React bundle map.
    // Restrict them even if future catalog values are untrusted.
    let path=Path::new(filename);
    if path.components().count()!=1 ||
       !filename.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'.'||b==b'_'||b==b'-') {
        return None;
    }
    Some(filename.to_owned())
}
fn product_image_paths(filename:&str)->Vec<PathBuf>{
    let mut paths=Vec::new();
    if !cfg!(debug_assertions)&&!cfg!(test){
        if let Ok(exe)=std::env::current_exe(){
            if let Some(dir)=exe.parent(){paths.push(dir.join("product-images").join(filename));}
        }
        return paths;
    }
    if let Ok(cwd)=std::env::current_dir(){
        for ancestor in cwd.ancestors().take(7){
            paths.push(ancestor.join("public/product-images").join(filename));
            paths.push(ancestor.join("product-images").join(filename));
        }
    }
    if let Ok(exe)=std::env::current_exe(){
        for ancestor in exe.ancestors().skip(1).take(7){
            paths.push(ancestor.join("public/product-images").join(filename));
            paths.push(ancestor.join("product-images").join(filename));
        }
    }
    paths
}
fn bytes_for_product(product:&Value)->Option<Vec<u8>>{
    if text(product,"imageOverride")=="HIDDEN" {return None;}
    let manual=||embedded_data(text(product,"imageData"));
    if text(product,"imageOverride")=="MANUAL" {return manual();}
    // Stored photos are authoritative; the shipped bundle is only a legacy fallback.
    if let Some(bytes)=manual(){return Some(bytes);}
    if let Some(filename)=historical_filename(product) {
        for path in product_image_paths(&filename){
            if let Ok(metadata)=fs::metadata(&path) {
                if metadata.is_file() && metadata.len()<=MAX_IMAGE_BYTES as u64 {
                    if let Ok(bytes)=fs::read(&path){return Some(bytes);}
                }
            }
        }
    }
    manual()
}

#[cfg(any(feature="product-image-migration",test))]
fn default_import_filename(product:&Value)->Option<String>{
    // Never alter an existing photo, a deliberate hide, or an archived product.
    if matches!(text(product,"imageOverride"),"HIDDEN"|"MANUAL")
        || product.get("imageData").is_some_and(|v| !v.is_null() && v.as_str()!=Some(""))
        || product.get("deletedAt").is_some_and(|v|!v.is_null())
        || product.get("supersededBy").is_some_and(|v|!v.is_null()) {
        return None;
    }
    historical_filename(product)
}

#[cfg(any(feature="product-image-migration",test))]
fn import_default_photos(state:&mut Value,mut load:impl FnMut(&str)->Result<String,String>)
    ->Result<usize,String>{
    let products=state["products"].as_array_mut().ok_or("상품 이미지 이전 대상 목록이 없습니다.")?;
    let mut count=0;
    for product in products{
        if let Some(filename)=default_import_filename(product){
            product["imageData"]=serde_json::Value::String(load(&filename)?);
            count+=1;
        }
    }
    Ok(count)
}

#[cfg(feature="product-image-migration")]
fn packaged_photo_data(filename:&str)->Result<String,String>{
    let path=std::env::current_exe().map_err(|e|e.to_string())?
        .parent().ok_or("프로그램 폴더를 확인할 수 없습니다.")?
        .join("product-images").join(filename);
    let metadata=fs::metadata(&path).map_err(|e|format!("{filename}: {e}"))?;
    // Match the existing editor's persisted data-URI size ceiling.
    if !metadata.is_file() || metadata.len()==0 || metadata.len()>1_100_000{
        return Err(format!("상품 이미지 이전 파일 크기 오류: {filename}"));
    }
    let bytes=fs::read(&path).map_err(|e|format!("{filename}: {e}"))?;
    if bytes.is_empty() || bytes.len()>1_100_000 || decode(&bytes).is_none(){
        return Err(format!("상품 이미지 이전 파일 형식 오류: {filename}"));
    }
    let mime=match image::guess_format(&bytes).map_err(|e|e.to_string())?{
        image::ImageFormat::Jpeg=>"image/jpeg",
        image::ImageFormat::Png=>"image/png",
        image::ImageFormat::WebP=>"image/webp",
        _=>return Err(format!("지원하지 않는 상품 이미지 형식: {filename}")),
    };
    let data=format!("data:{mime};base64,{}",STANDARD.encode(&bytes));
    if data.len()>1_500_000{return Err(format!("상품 이미지 이전 저장 크기 오류: {filename}"));}
    Ok(data)
}


#[cfg(any(feature="product-image-migration",test))]
const PACK_MANIFEST:&str="bando-image-pack.json";

#[cfg(any(feature="product-image-migration",test))]
fn ordinary_entry(meta:&fs::Metadata)->bool{
    if meta.file_type().is_symlink(){return false;}
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reject junctions and every other Windows reparse point.
        if meta.file_attributes() & 0x400 != 0{return false;}
    }
    true
}

#[cfg(any(feature="product-image-migration",test))]
fn sha256_hex(bytes:&[u8])->String{
    use sha2::{Digest,Sha256};
    format!("{:x}",Sha256::digest(bytes))
}

// Only a real, manifested distribution directory beside the running EXE
// may be cleaned. Never recurse or remove unrelated user files.
#[cfg(any(feature="product-image-migration",test))]
fn pack_cleanup_plan(root:&Path)->Result<Option<Vec<PathBuf>>,String>{
    let metadata=match fs::symlink_metadata(root){
        Ok(m)=>m,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),
        Err(e)=>return Err(e.to_string()),
    };
    if !metadata.is_dir() || !ordinary_entry(&metadata){return Ok(None);}
    let manifest=root.join(PACK_MANIFEST);
    let metadata=match fs::symlink_metadata(&manifest){
        Ok(m)=>m,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),
        Err(e)=>return Err(e.to_string()),
    };
    if !metadata.is_file() || !ordinary_entry(&metadata) || metadata.len()>128*1024{return Ok(None);}
    let raw=fs::read_to_string(&manifest).map_err(|e|e.to_string())?;
    let hashes:HashMap<String,String>=serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e|e.to_string())?;
    let mapped:HashMap<String,String>=serde_json::from_str(BUNDLED).map_err(|e|e.to_string())?;
    let names:std::collections::HashSet<&str>=mapped.values().map(String::as_str).collect();
    if hashes.len()!=names.len() || !names.iter().all(|name|hashes.contains_key(*name)){
        return Err("배포 이미지 목록 검증 실패: 원본을 유지합니다.".into());
    }
    let mut files=Vec::new();
    for (name,hash) in hashes{
        if !name.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'.'|b'_'|b'-'))
            || matches!(name.as_str(),"."|"..") || hash.len()!=64
            || !hash.bytes().all(|b|b.is_ascii_hexdigit()){
            return Err("배포 이미지 목록 형식 오류: 원본을 유지합니다.".into());
        }
        let path=root.join(name);
        let metadata=match fs::symlink_metadata(&path){
            Ok(m)=>m,
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>continue, // interrupted cleanup
            Err(e)=>return Err(e.to_string()),
        };
        if !metadata.is_file() || !ordinary_entry(&metadata) || metadata.len()>MAX_IMAGE_BYTES as u64{
            return Err("배포 이미지 외부 파일 또는 링크 발견: 원본을 유지합니다.".into());
        }
        if !sha256_hex(&fs::read(&path).map_err(|e|e.to_string())?).eq_ignore_ascii_case(&hash){
            return Err("배포 이미지가 변경되었습니다: 원본을 유지합니다.".into());
        }
        files.push(path);
    }
    Ok(Some(files))
}

#[cfg(any(feature="product-image-migration",test))]
fn all_live_mapped_photos_stored(state:&Value)->Result<(),String>{
    for product in state["products"].as_array().ok_or("상품 이미지 조회 오류")?{
        if historical_filename(product).is_none()
            || text(product,"imageOverride")=="HIDDEN"
            || product.get("deletedAt").is_some_and(|v|!v.is_null())
            || product.get("supersededBy").is_some_and(|v|!v.is_null()){
            continue;
        }
        if embedded_data(text(product,"imageData")).and_then(|b|decode(&b)).is_none(){
            return Err("SQLite 상품 이미지 재조회 검증 실패: 배포 이미지 원본을 유지합니다.".into());
        }
    }
    Ok(())
}

#[cfg(any(feature="product-image-migration",test))]
fn remove_verified_pack(root:&Path,files:Vec<PathBuf>)->Result<(),String>{
    for path in files{
        fs::remove_file(path).map_err(|e|e.to_string())?;
    }
    fs::remove_file(root.join(PACK_MANIFEST)).map_err(|e|e.to_string())?;
    // Only remove an empty directory. Unknown user files are never deleted.
    if fs::read_dir(root).map_err(|e|e.to_string())?.next().is_none(){
        fs::remove_dir(root).map_err(|e|e.to_string())?;
    }
    Ok(())
}

/// One-time per-product import and verified distribution cleanup.
/// Never mutate a debug or TEST DB.
#[cfg(feature="product-image-migration")]
pub fn migrate_bound_default_photos()->Result<usize,String>{
    if cfg!(debug_assertions)||crate::business_state::test_launch(){
        return Ok(0);
    }
    let db=crate::business_state::authorized_business_write_path()?;
    let exe=std::env::current_exe().map_err(|e|e.to_string())?;
    let pack=exe.parent().ok_or("프로그램 폴더 확인 실패")?.join("product-images");
    let plan=if exe.file_name().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("Asterism.exe")||s.eq_ignore_ascii_case("별무리.exe")||s.eq_ignore_ascii_case("BANDO-HUB.exe")){
        pack_cleanup_plan(&pack)?
    }else{None};
    let catalog=crate::business_state::load_product_maintenance_snapshot()?;
    let needed=catalog["products"].as_array().ok_or("상품 목록 오류")?.iter()
        .any(|p|default_import_filename(p).is_some());
    if !needed && plan.is_none(){return Ok(0);}
    drop(catalog);
    let mut conn=crate::business_state::open_business_connection(&db,rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e|e.to_string())?;
    conn.execute_batch("PRAGMA foreign_keys=ON").map_err(|e|e.to_string())?;
    let mut state=bando_data_access::read_v2_snapshot(&conn)?;
    let revision=state["revision"].as_u64().ok_or("상품 이미지 이전 DB revision 오류")?;
    let changed=import_default_photos(&mut state,packaged_photo_data)?;
    if changed>0||plan.is_some(){
        let base=conn.backup_base(true)?.ok_or("상품 이미지 이전 백업 경로 오류")?;
        if changed>0{
            bando_data_access::backup_service::manual_backup(&conn,&base)?;
            // Canonical revision-CAS writer rejects concurrent changes atomically.
            bando_data_access::write_v2_snapshot(&mut conn,state,revision,false)?;
        }
        if plan.is_some(){
            // Read the committed SQLite data, not a display fallback or draft.
            let stored=bando_data_access::read_v2_snapshot(&conn)?;
            all_live_mapped_photos_stored(&stored)?;
            // Preserve a verified post-import recovery point before any deletion.
            bando_data_access::backup_service::manual_backup(&conn,&base)?;
            // Recheck source identity immediately before cleanup.
            if let Some(files)=pack_cleanup_plan(&pack)?{
                remove_verified_pack(&pack,files)?;
            }
        }
    }
    Ok(changed)
}

fn cache_identity(product:&Value)->String{
    use std::hash::{Hash,Hasher};
    let mut hasher=std::collections::hash_map::DefaultHasher::new();
    for key in ["id","imageOverride","imageData","siteId","sourceProductId"] {
        // Uploaded data URIs can contain 1.5M characters. Hash the borrowed
        // source directly instead of allocating an equally large JSON string
        // on every egui repaint.
        if let Some(text)=product.get(key).and_then(Value::as_str) {
            text.hash(&mut hasher);
        }else{
            product.get(key).map(Value::to_string).hash(&mut hasher);
        }
    }
    format!("product-photo:{:016x}",hasher.finish())
}
fn decode(bytes:&[u8])->Option<egui::ColorImage>{
    let image=image::load_from_memory(bytes).ok()?;
    let (width,height)=(image.width(),image.height());
    if width==0 || height==0 || (width as u64)*(height as u64)>MAX_PIXELS {
        return None;
    }
    let rgba=image.into_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [width as usize,height as usize],rgba.as_raw()
    ))
}

/// React ProductManager image registration parity. The picker never writes
/// to SQLite directly: it returns only staged imageData for the existing
/// product-upsert CAS boundary, after bounded validation/optimization.
pub fn choose_and_optimize_photo()->Result<Option<String>,String>{
    #[cfg(not(windows))]
    {
        Err("상품 이미지 선택은 현재 Windows egui에서 사용할 수 있습니다.".into())
    }
    #[cfg(windows)]
    {
        let path=rfd::FileDialog::new()
            .add_filter("상품 이미지",&["jpg","jpeg","png","webp"])
            .pick_file();
        let Some(path)=path else{return Ok(None)};
        let metadata=fs::metadata(&path).map_err(|err|
            format!("선택한 이미지 정보를 읽을 수 없습니다: {err}")
        )?;
        if metadata.len()==0 || metadata.len()>5*1024*1024{
            return Err("이미지는 JPG, PNG, WEBP 형식이며 5MB 이하여야 합니다.".into());
        }
        let ext=path.extension().and_then(|x|x.to_str())
            .unwrap_or("").to_ascii_lowercase();
        if !matches!(ext.as_str(),"jpg"|"jpeg"|"png"|"webp"){
            return Err("이미지는 JPG, PNG, WEBP 형식이어야 합니다.".into());
        }
        let bytes=fs::read(&path).map_err(|err|
            format!("상품 이미지를 읽을 수 없습니다: {err}")
        )?;
        let image=image::load_from_memory(&bytes).map_err(|_|
            "이미지를 열 수 없습니다. 파일 형식을 확인하세요.".to_owned()
        )?;
        if image.width()==0 || image.height()==0 ||
            (image.width() as u64)*(image.height() as u64)>30_000_000{
            return Err("해상도가 너무 높은 이미지입니다. 크기를 줄인 뒤 다시 등록하세요.".into());
        }
        // Use the same descending dimension limits as React. WebP is
        // encoded locally, including alpha; no external image host is used.
        for edge in [1024,840,700,560]{
            let scale=(edge as f64 / image.width().max(image.height()) as f64)
                .min(1.0);
            let width=((image.width() as f64*scale).round() as u32).max(1);
            let height=((image.height() as f64*scale).round() as u32).max(1);
            let scaled=image.resize_exact(
                width,height,image::imageops::FilterType::Lanczos3
            );
            let mut output=std::io::Cursor::new(Vec::new());
            if scaled.write_to(&mut output,image::ImageFormat::WebP).is_ok(){
                let encoded=format!(
                    "data:image/webp;base64,{}",STANDARD.encode(output.into_inner())
                );
                if encoded.len()<=1_500_000{return Ok(Some(encoded));}
            }
        }
        Err("압축 후에도 이미지가 큽니다. 다른 사진을 선택하세요.".into())
    }
}

#[derive(Default)]
pub struct ProductImageCache{
    textures:HashMap<String,Option<TextureHandle>>,
}
impl ProductImageCache {
    pub fn clear(&mut self){self.textures.clear();}
    pub fn paint(&mut self,ui:&mut Ui,product:&Value,rect:Rect){
        let palette=theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal);
        ui.painter().rect_filled(rect,theme::CONTROL_RADIUS as f32,palette.fill);
        let key=cache_identity(product);
        if !self.textures.contains_key(&key){
            let texture=bytes_for_product(product).and_then(|bytes|decode(&bytes))
                .map(|image|ui.ctx().load_texture(
                    key.clone(),image,TextureOptions::LINEAR
                ));
            self.textures.insert(key.clone(),texture);
        }
        if let Some(Some(texture))=self.textures.get(&key){
            let native=texture.size_vec2();
            let scale=(rect.width()/native.x).min(rect.height()/native.y);
            let size=native*scale;
            let destination=Rect::from_center_size(rect.center(),size);
            ui.painter().image(texture.id(),destination,
                Rect::from_min_max(egui::pos2(0.0,0.0),egui::pos2(1.0,1.0)),
                theme::image_tint());
        }else{
            ui.painter().text(rect.center(),egui::Align2::CENTER_CENTER,
                "상품 사진 없음",typography::product_image_placeholder_font(),theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
        }
        // Draw the inside border last, including the missing-photo surface.
        theme::paint_surface_outline(ui.painter(),rect,theme::CONTROL_RADIUS,palette.border);
    }
    pub fn photo(&mut self,ui:&mut Ui,product:&Value,size:f32){
        let (rect,_)=ui.shared_allocate_exact_size(Vec2::splat(size),egui::Sense::hover());
        self.paint(ui,product,rect);
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn pack_cleanup_only_removes_manifested_original_files_and_empty_directory(){
        let root=std::env::temp_dir().join(format!("bando-photo-test-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let names:HashMap<String,String>=serde_json::from_str(BUNDLED).unwrap();
        let hashes:HashMap<String,String>=names.into_values()
            .map(|name|(name,sha256_hex(b"original"))).collect();
        fs::write(root.join(PACK_MANIFEST),serde_json::to_vec(&hashes).unwrap()).unwrap();
        fs::write(root.join("100.jpg"),b"modified").unwrap();
        assert!(pack_cleanup_plan(&root).is_err());
        assert!(root.join("100.jpg").exists());
        fs::write(root.join("100.jpg"),b"original").unwrap();
        fs::write(root.join("user.txt"),b"keep").unwrap();
        let plan=pack_cleanup_plan(&root).unwrap().unwrap();
        remove_verified_pack(&root,plan).unwrap();
        assert!(!root.join("100.jpg").exists());
        assert!(root.join("user.txt").exists());
        fs::remove_file(root.join("user.txt")).unwrap();
        fs::write(root.join(PACK_MANIFEST),serde_json::to_vec(&hashes).unwrap()).unwrap();
        remove_verified_pack(&root,pack_cleanup_plan(&root).unwrap().unwrap()).unwrap();
        assert!(!root.exists());
    }

    #[test]
    fn cleanup_requires_decodable_stored_photo_and_respects_hidden_products(){
        let mut state=json!({"products":[{"siteId":"100"}]});
        assert!(all_live_mapped_photos_stored(&state).is_err());
        state["products"][0]["imageOverride"]=json!("HIDDEN");
        assert!(all_live_mapped_photos_stored(&state).is_ok());
    }

    #[test]
    fn default_import_preserves_existing_photos_hidden_and_archived_products(){
        let mut state=json!({"products":[
            {"id":"a","siteId":"100"},
            {"id":"b","siteId":"100","imageOverride":"MANUAL","imageData":"existing"},
            {"id":"c","siteId":"100","imageOverride":"HIDDEN"},
            {"id":"d","siteId":"100","imageData":"legacy"},
            {"id":"e","siteId":"100","deletedAt":"old"},
            {"id":"f","siteId":"unmapped"}
        ],"orders":[{"id":"unchanged"}]});
        let mut expected=state.clone();
        let data="data:image/png;base64,aGVsbG8=";
        expected["products"][0]["imageData"]=json!(data);
        assert_eq!(import_default_photos(&mut state,|filename|{
            assert_eq!(filename,"100.jpg"); Ok(data.to_owned())
        }).unwrap(),1);
        assert_eq!(state,expected);
        assert_eq!(bytes_for_product(&state["products"][0]),Some(b"hello".to_vec()));
        assert_eq!(import_default_photos(&mut state,|_|panic!("already imported")).unwrap(),0);
    }

    #[test]
    fn legacy_site_images_only_resolve_from_known_bundle_ids(){
        assert_eq!(historical_filename(&json!({"siteId":"100"})).as_deref(),
            Some("100.jpg"));
        assert_eq!(historical_filename(&json!({"sourceProductId":"310"})).as_deref(),
            Some("310.png"));
        assert!(historical_filename(&json!({"siteId":"709"})).is_none());
        assert!(historical_filename(&json!({"siteId":"../../foo"})).is_none());
    }
    #[test]
    fn bd709_seed_product_resolves_to_an_actual_bundled_photo(){
        // Regression for the screenshot: BD 709 black perforated top,
        // catalog siteId=48, has an existing versioned 48.jpg photo.
        let original:Value=serde_json::from_str(include_str!(
            "../../crates/bando-data-access/resources/state-seed.json"
        )).expect("valid catalog seed");
        let product=original["products"].as_array().unwrap().iter()
            .find(|p|text(p,"name")=="BD 709 / 블랙 / 타공 상판")
            .expect("registered BD 709");
        assert_eq!(text(product,"siteId"),"48");
        assert_eq!(historical_filename(product).as_deref(),Some("48.jpg"));
        let path=Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../public/product-images/48.jpg");
        let bytes=fs::read(path).expect("bundle image remains present");
        assert!(decode(&bytes).is_some(),"actual BD 709 image must be decodable");
    }

    #[test]
    fn react_image_override_semantics_are_preserved(){
        let bytes="data:image/png;base64,aGVsbG8=";
        let manual=json!({"imageOverride":"MANUAL","imageData":bytes});
        assert_eq!(bytes_for_product(&manual),Some(b"hello".to_vec()));
        let hidden=json!({"imageOverride":"HIDDEN","imageData":bytes,
            "siteId":"100"});
        assert!(bytes_for_product(&hidden).is_none());
        let automatic=json!({"imageData":bytes,"siteId":"missing"});
        assert_eq!(bytes_for_product(&automatic),Some(b"hello".to_vec()));
    }
    #[test]
    fn distinct_manual_images_never_reuse_the_previous_product_texture(){
        let a=json!({"id":"p","imageOverride":"MANUAL","imageData":"a"});
        let b=json!({"id":"p","imageOverride":"MANUAL","imageData":"b"});
        assert_ne!(cache_identity(&a),cache_identity(&b));
    }
}
