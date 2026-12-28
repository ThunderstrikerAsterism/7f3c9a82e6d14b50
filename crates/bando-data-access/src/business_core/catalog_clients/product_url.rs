use url::Url;

/// A stored, employee-supplied browser/message link is not permission
/// for native HTTP collection. Reject ambiguous or credential-bearing input
/// before parsing; preserve the original registered URL when accepted.
pub fn product_url_ok(value: &str) -> bool {
    if value.chars().any(|c|c.is_control()||c.is_whitespace()||c=='\\'){return false;}
    let Some((scheme,rest))=value.split_once("://") else{return false;};
    if !scheme.eq_ignore_ascii_case("https"){return false;}
    let authority=rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty()||authority.contains('@'){return false;}
    let Ok(url)=Url::parse(value) else{return false;};
    url.scheme()=="https"&&url.host_str().is_some()
        &&url.username().is_empty()&&url.password().is_none()
}
