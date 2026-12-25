//! Shared public trust-configuration checks for the native app and packager.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

pub fn endpoint(value: &str, allow_test_loopback: bool) -> Result<url::Url, &'static str> {
    if value.trim() != value {
        return Err("invalid_endpoint");
    }
    let parsed = url::Url::parse(value).map_err(|_| "invalid_endpoint")?;
    let secure = parsed.scheme() == "https"
        || (allow_test_loopback && parsed.scheme() == "http" && parsed.host_str() == Some("127.0.0.1"));
    if !secure || parsed.host_str().is_none() || !parsed.username().is_empty()
        || parsed.password().is_some() || parsed.query().is_some()
        || parsed.fragment().is_some() || parsed.path() != "/"
    {
        return Err("invalid_endpoint");
    }
    Ok(parsed)
}

pub fn public_key(value: &str) -> Result<[u8; 32], &'static str> {
    if value.len() != 43 {
        return Err("invalid_public_key");
    }
    let bytes = URL_SAFE_NO_PAD.decode(value).map_err(|_| "invalid_public_key")?;
    let key: [u8; 32] = bytes.try_into().map_err(|_| "invalid_public_key")?;
    if URL_SAFE_NO_PAD.encode(key) != value {
        return Err("invalid_public_key");
    }
    Ok(key)
}
