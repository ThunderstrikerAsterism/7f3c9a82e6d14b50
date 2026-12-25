//! Explicit release authentication mode; never consult private credentials.
use super::{Result, fail, archive, trust_config};
use std::{env, process::Command};

const ENDPOINT: &str = "ASTERISM_LICENSE_ENDPOINT";
const PUBLIC_KEY: &str = "ASTERISM_LICENSE_PUBLIC_KEY";
const REQUIRED: &str = "ASTERISM_LICENSE_REQUIRED";

pub struct Candidate {
    pair: Option<(String, String, [u8; 32])>,
}

fn process_value(name: &str) -> Result<Option<String>> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => fail("Invalid license build configuration"),
    }
}

impl Candidate {
    pub fn from_process(licensed: bool) -> Result<Self> {
        Self::resolve(licensed, process_value(ENDPOINT)?, process_value(PUBLIC_KEY)?, process_value(REQUIRED)?)
    }
    fn resolve(licensed: bool, endpoint: Option<String>, key: Option<String>, marker: Option<String>) -> Result<Self> {
        if !licensed {
            if endpoint.is_some() || key.is_some() || marker.is_some() {
                return fail("Explicit Licensed packaging mode required for license configuration");
            }
            return Ok(Self { pair: None });
        }
        if marker.as_deref().is_some_and(|v| v != "1") {
            return fail("Invalid license-required marker");
        }
        let endpoint = endpoint.ok_or("Licensed packaging requires an HTTPS endpoint")?;
        let key = key.ok_or("Licensed packaging requires a public verification key")?;
        trust_config::endpoint(&endpoint, false).map_err(|_| "Invalid license HTTPS endpoint")?;
        let decoded = trust_config::public_key(&key).map_err(|_| "Invalid license public verification key")?;
        Ok(Self { pair: Some((endpoint, key, decoded)) })
    }
    pub fn configure_build(&self, cargo: &mut Command) {
        cargo.env_remove(ENDPOINT).env_remove(PUBLIC_KEY).env_remove(REQUIRED);
        if let Some((endpoint, key, _)) = &self.pair {
            cargo.env(ENDPOINT, endpoint).env(PUBLIC_KEY, key).env(REQUIRED, "1");
        }
    }
    pub fn mode(&self) -> &'static str {
        if self.pair.is_some() { "licensed" } else { "preactivation" }
    }
    pub fn fingerprint(&self) -> Option<String> {
        self.pair.as_ref().map(|(_, _, key)| archive::hash_bytes(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

    fn resolve(licensed: bool, endpoint: Option<&str>, key: Option<&str>, marker: Option<&str>) -> Result<Candidate> {
        Candidate::resolve(licensed, endpoint.map(str::to_owned), key.map(str::to_owned), marker.map(str::to_owned))
    }

    #[test]
    fn absent_configuration_only_permitted_before_activation() {
        assert_eq!(resolve(false, None, None, None).unwrap().mode(), "preactivation");
        let key = URL_SAFE_NO_PAD.encode([7u8;32]);
        for (endpoint, public, marker) in [(None,None,None), (Some("https://example.invalid/"),None,None),
            (None,Some(key.as_str()),None), (Some(""),Some(key.as_str()),None),
            (Some("https://example.invalid/"),Some(""),None),
            (Some("https://example.invalid/"),Some(key.as_str()),Some("0"))] {
            assert!(resolve(true,endpoint,public,marker).is_err());
        }
        for (endpoint, public, marker) in [(Some(""),None,None),
            (Some("https://example.invalid/"),Some(key.as_str()),None), (None,None,Some("1"))] {
            assert!(resolve(false,endpoint,public,marker).is_err());
        }
    }

    #[test]
    fn licensed_candidate_and_child_only_use_validated_pair() {
        let key = URL_SAFE_NO_PAD.encode([7u8;32]);
        for invalid in ["http://127.0.0.1/", "https://user@example.invalid/", "https://example.invalid/a",
            "https://example.invalid/?q=1", "https://example.invalid/#frag", " https://example.invalid/"] {
            assert!(resolve(true,Some(invalid),Some(&key),None).is_err());
        }
        for invalid in ["", "bad", &format!("{key}="), &URL_SAFE_NO_PAD.encode([7u8;31])] {
            assert!(resolve(true,Some("https://example.invalid/"),Some(invalid),None).is_err());
        }
        let candidate = resolve(true,Some("https://example.invalid/"),Some(&key),None).unwrap();
        assert_eq!(candidate.mode(),"licensed");
        assert_eq!(candidate.fingerprint(),Some(archive::hash_bytes(&[7u8;32])));
        let mut command = Command::new("cargo");
        command.env(ENDPOINT,"old").env(PUBLIC_KEY,"old").env(REQUIRED,"old");
        candidate.configure_build(&mut command);
        let args = command.get_envs().collect::<std::collections::BTreeMap<_,_>>();
        assert_eq!(args[std::ffi::OsStr::new(ENDPOINT)],Some(std::ffi::OsStr::new("https://example.invalid/")));
        assert_eq!(args[std::ffi::OsStr::new(PUBLIC_KEY)],Some(std::ffi::OsStr::new(&key)));
        assert_eq!(args[std::ffi::OsStr::new(REQUIRED)],Some(std::ffi::OsStr::new("1")));
        resolve(false,None,None,None).unwrap().configure_build(&mut command);
        let args = command.get_envs().collect::<std::collections::BTreeMap<_,_>>();
        for name in [ENDPOINT,PUBLIC_KEY,REQUIRED] { assert_eq!(args[std::ffi::OsStr::new(name)],None); }
    }
}
