//! LIC-04: single, fail-closed write admission for explicitly configured builds.
//! Unconfigured builds retain the pre-license behavior until release approval.
use std::{sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool,Ordering}}, time::Instant};

pub(crate) const DENIED: &str = "라이선스 인증이 필요합니다. 기존 정보 조회, 백업, 내보내기는 가능합니다.";
pub(crate) const RESTART_REQUIRED: &str = "기존 데이터 이전을 완료하려면 별무리를 다시 실행해 주세요. 기존 정보 조회, 백업, 내보내기는 가능합니다.";
static STARTUP_MAINTENANCE_PENDING:AtomicBool=AtomicBool::new(false);
// Set only during startup, before any business worker or editor exists.
// A valid license does not authorize writes into a partially migrated DB.
pub(crate) fn require_maintenance_restart(){
    STARTUP_MAINTENANCE_PENDING.store(true,Ordering::Release);
}
pub(crate) fn maintenance_restart_required()->bool{
    STARTUP_MAINTENANCE_PENDING.load(Ordering::Acquire)
}
#[cfg(test)]
pub(crate) fn simulate_process_restart_after_maintenance_test(){
    STARTUP_MAINTENANCE_PENDING.store(false,Ordering::Release);
}
#[derive(Clone, Copy)]
enum Access {
    Unconfigured,
    Restricted,
    ValidUntil(Instant),
}
struct State {
    access: Access,
    epoch: u64,
}
struct Gate(Mutex<State>);
impl Gate {
    fn new(configured: bool) -> Self {
        Self(Mutex::new(State {
            access: if configured { Access::Restricted } else { Access::Unconfigured },
            epoch: 0,
        }))
    }
    fn refresh_expiry(state: &mut State, now: Instant) {
        if matches!(state.access, Access::ValidUntil(end) if now >= end) {
            state.access = Access::Restricted;
            state.epoch = state.epoch.wrapping_add(1);
        }
    }
    fn update(&self, deadline: Option<Instant>, now: Instant) {
        let Ok(mut state) = self.0.lock() else { return };
        Self::refresh_expiry(&mut state, now);
        if matches!(state.access, Access::Unconfigured) { return }
        let next = deadline.filter(|end| *end > now)
            .map(Access::ValidUntil).unwrap_or(Access::Restricted);
        if matches!(state.access, Access::Restricted) != matches!(next, Access::Restricted) {
            state.epoch = state.epoch.wrapping_add(1);
        }
        state.access = next;
    }
    fn permit(self: &Arc<Self>, now: Instant) -> Result<WritePermit, String> {
        let mut state = self.0.lock().map_err(|_| DENIED.to_owned())?;
        Self::refresh_expiry(&mut state, now);
        if matches!(state.access, Access::Restricted) { return Err(DENIED.into()) }
        Ok(WritePermit { gate: self.clone(), epoch: state.epoch, enforced: !matches!(state.access, Access::Unconfigured) })
    }
}

#[derive(Clone)]
pub(crate) struct WritePermit {
    gate: Arc<Gate>,
    epoch: u64,
    enforced: bool,
}
impl WritePermit {
    pub(crate) fn generation(&self)->u64 { self.epoch }
    fn valid_at(&self, now: Instant) -> bool {
        let Ok(mut state) = self.gate.0.lock() else { return false };
        Gate::refresh_expiry(&mut state, now);
        self.epoch == state.epoch && !matches!(state.access, Access::Restricted)
    }
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.valid_at(Instant::now()) { Ok(()) } else { Err(DENIED.into()) }
    }
    pub(crate) fn protect_connection(self, conn: &mut rusqlite::Connection) -> Result<(), String> {
        self.validate()?;
        if !self.enforced { return Ok(()) }
        // SQLite aborts and rolls back an entire transaction when the hook
        // returns true. Reauthentication cannot revive an obsolete permit.
        conn.commit_hook(Some(move || !self.valid_at(Instant::now())))
            .map_err(|_| DENIED.to_owned())?;
        Ok(())
    }
}
fn enforcement_required(marker: Option<&str>, endpoint: Option<&str>, key: Option<&str>) -> bool {
    marker.is_some() || endpoint.is_some() || key.is_some()
}
fn global() -> Arc<Gate> {
    static GATE: OnceLock<Arc<Gate>> = OnceLock::new();
    GATE.get_or_init(|| Arc::new(Gate::new(enforcement_required(
        option_env!("ASTERISM_LICENSE_REQUIRED"),
        option_env!("ASTERISM_LICENSE_ENDPOINT"),
        option_env!("ASTERISM_LICENSE_PUBLIC_KEY"),
    )))).clone()
}
#[cfg(test)]
thread_local! {
    static TEST_GATE: std::cell::RefCell<Option<Arc<Gate>>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
static ISOLATED_PROCESS_GATE:Mutex<Option<Arc<Gate>>>=Mutex::new(None);
fn current_gate() -> Arc<Gate> {
    #[cfg(test)]
    if let Some(gate) = TEST_GATE.with(|slot| slot.borrow().clone()) { return gate }
    #[cfg(test)]
    if let Some(gate)=ISOLATED_PROCESS_GATE.lock().unwrap().clone(){return gate}
    global()
}
// Used ONLY by the ignored, explicitly filtered single-process integration
// test; real worker threads must observe that same synthetic authority.
#[cfg(test)]
pub(crate) fn with_isolated_process_synthetic_gate<T>(f:impl FnOnce(&dyn Fn(Option<Instant>))->T)->T{
    assert!(std::env::args().any(|arg|arg=="--ignored"));
    assert!(std::env::args().any(|arg|arg.ends_with("license_access_native_settings_preview_backup_and_restore")));
    let gate=Arc::new(Gate::new(true));
    {
        let mut slot=ISOLATED_PROCESS_GATE.lock().unwrap();
        assert!(slot.is_none());
        *slot=Some(gate.clone());
    }
    struct Reset;
    impl Drop for Reset{fn drop(&mut self){*ISOLATED_PROCESS_GATE.lock().unwrap()=None;}}
    let _reset=Reset;
    f(&|deadline|gate.update(deadline,Instant::now()))
}
// Explicit isolated fault injection only, never compiled into the app.
#[cfg(test)]
pub(crate) fn revoke_active_isolated_test_gate(){
    let gate=ISOLATED_PROCESS_GATE.lock().unwrap().as_ref().unwrap().clone();
    gate.update(None,Instant::now());
}
pub(crate) fn report(deadline: Option<Instant>) {
    global().update(deadline, Instant::now());
}
pub(crate) fn permit() -> Result<WritePermit, String> {
    let permit=current_gate().permit(Instant::now())?;
    if maintenance_restart_required(){return Err(RESTART_REQUIRED.into());}
    Ok(permit)
}
pub(crate) fn allowed() -> bool {
    permit().is_ok()
}
#[cfg(test)]
pub(crate) fn with_synthetic_gate<T>(f: impl FnOnce(&dyn Fn(Option<Instant>)) -> T) -> T {
    let gate=Arc::new(Gate::new(true));
    let old=TEST_GATE.with(|slot|slot.replace(Some(gate.clone())));
    struct Reset(Option<Arc<Gate>>);
    impl Drop for Reset {
        fn drop(&mut self){ TEST_GATE.with(|slot| {slot.replace(self.0.take());}); }
    }
    let _reset=Reset(old);
    f(&|deadline|gate.update(deadline,Instant::now()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn license_access_candidate_identity_stays_restricted_without_trust_values() {
        let now = Instant::now();
        for (marker, endpoint, key) in [
            (Some("1"), None, None), (Some(""), None, None),
            (Some("1"), Some("https://example.invalid/"), None),
            (Some("1"), None, Some("invalid")),
            (None, Some(""), None), (None, None, Some("")),
        ] {
            let gate = Arc::new(Gate::new(enforcement_required(marker, endpoint, key)));
            assert!(gate.permit(now).is_err());
        }
        let legacy = Arc::new(Gate::new(enforcement_required(None, None, None)));
        assert!(legacy.permit(now).is_ok());
    }

    #[test]
    fn license_access_expiry_denial_and_renewal_epoch() {
        let gate=Arc::new(Gate::new(true));
        let now=Instant::now();
        assert!(gate.permit(now).is_err());
        gate.update(Some(now+Duration::from_secs(10)),now);
        let first=gate.permit(now).unwrap();
        gate.update(Some(now+Duration::from_secs(20)),now);
        assert!(first.valid_at(now+Duration::from_secs(15)));
        assert!(!first.valid_at(now+Duration::from_secs(20)));
        gate.update(Some(now+Duration::from_secs(30)),now+Duration::from_secs(21));
        assert!(!first.valid_at(now+Duration::from_secs(21)));
        let second=gate.permit(now+Duration::from_secs(21)).unwrap();
        gate.update(None,now+Duration::from_secs(22));
        assert!(!second.valid_at(now+Duration::from_secs(22)));
        let legacy=Arc::new(Gate::new(false));
        legacy.update(None,now);
        assert!(legacy.permit(now).is_ok());
    }

    #[test]
    fn license_access_revoke_rolls_back_sqlite_commit_and_autocommit() {
        let gate=Arc::new(Gate::new(true));
        let now=Instant::now();
        gate.update(Some(now+Duration::from_secs(60)),now);
        let mut conn=rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE sample(value INTEGER); INSERT INTO sample VALUES(1);").unwrap();
        gate.permit(now).unwrap().protect_connection(&mut conn).unwrap();
        conn.execute_batch("BEGIN; UPDATE sample SET value=2;").unwrap();
        gate.update(None,Instant::now());
        assert!(conn.execute_batch("COMMIT").is_err());
        assert_eq!(conn.query_row("SELECT value FROM sample",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert!(conn.execute("UPDATE sample SET value=3",[]).is_err());
        assert_eq!(conn.query_row("SELECT value FROM sample",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        gate.update(Some(Instant::now()+Duration::from_secs(60)),Instant::now());
        assert!(conn.execute("UPDATE sample SET value=4",[]).is_err());
        gate.permit(Instant::now()).unwrap().protect_connection(&mut conn).unwrap();
        conn.execute("UPDATE sample SET value=5",[]).unwrap();
    }
}
