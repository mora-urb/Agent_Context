use crate::auth::{AuthError, AuthManager};
use crate::cache::DiskCache;
use thiserror::Error;
use reqwest::Client;

#[derive(Debug, Error)]
pub enum ProxyError {
    #[error("error de autenticación: {0}")]
    Auth(#[from] AuthError),
    #[error("error de caché: {0}")]
    Cache(#[from] crate::cache::CacheError),
    #[error("error de red: {0}")]
    Network(String),
    #[error("URL inválida: {0}")]
    InvalidUrl(String),
}

#[derive(Debug)]
pub struct ProxyResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    pub from_cache: bool,
}

/// Decide si una respuesta es cacheable
pub fn is_cacheable(status: u16, content_type: &str) -> bool {
    if ![200, 203, 204, 206, 300, 301].contains(&status) {
        return false;
    }
    let non_cacheable_types = ["application/json"];
    !non_cacheable_types.iter().any(|t| content_type.starts_with(t))
}

/// Construye la cache key a partir de la URL
pub fn build_cache_key(url: &str) -> String {
    url.to_lowercase()
        .trim_end_matches('/')
        .to_string()
}

/// Valida que una URL tiene esquema http o https
pub fn validate_url(url: &str) -> Result<(), ProxyError> {
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(())
    } else {
        Err(ProxyError::InvalidUrl(format!("esquema inválido: {}", url)))
    }
}

#[derive(Debug, PartialEq)]
pub enum AuthMethod {
    ApiKey(String),
    SessionToken(String),
    None,
}

pub fn extract_auth(
    api_key_header: Option<&str>,
    session_header: Option<&str>,
) -> AuthMethod {
    if let Some(key) = api_key_header {
        if !key.is_empty() {
            return AuthMethod::ApiKey(key.to_string());
        }
    }
    if let Some(token) = session_header {
        if !token.is_empty() {
            return AuthMethod::SessionToken(token.to_string());
        }
    }
    AuthMethod::None
}

pub fn validate_auth(
    method: &AuthMethod,
    auth: &AuthManager,
) -> Result<String, ProxyError> {
    match method {
        AuthMethod::ApiKey(key) => auth.validate_api_key(key).map_err(ProxyError::Auth),
        AuthMethod::SessionToken(token) => auth.validate_session(token).map_err(ProxyError::Auth),
        AuthMethod::None => Err(ProxyError::Auth(AuthError::Unauthorized)),
    }
}

/// Hace forwarding real al origen y devuelve la respuesta
pub async fn fetch_from_origin(
    client: &Client,
    url: &str,
) -> Result<ProxyResponse, ProxyError> {
    let response = client
        .get(url)
        .header("User-Agent", "ZonalCache/0.1")
        .send()
        .await
        .map_err(|e| ProxyError::Network(e.to_string()))?;

    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();

    let body = response
        .bytes()
        .await
        .map_err(|e| ProxyError::Network(e.to_string()))?
        .to_vec();

    Ok(ProxyResponse {
        status,
        content_type,
        body,
        from_cache: false,
    })
}

/// Procesa un request completo: auth → caché → forwarding → guardar
pub async fn handle_proxy_request(
    url: &str,
    auth_method: &AuthMethod,
    auth: &AuthManager,
    cache: &mut DiskCache,
    client: &Client,
) -> Result<ProxyResponse, ProxyError> {
    // 1. Validar URL
    validate_url(url)?;

    // 2. Autenticar
    validate_auth(auth_method, auth)?;

    // 3. Buscar en caché
    let key = build_cache_key(url);
    if cache.contains(&key) {
        let (body, content_type, status) = cache
            .get(&key)
            .await
            .map_err(ProxyError::Cache)?;
        return Ok(ProxyResponse {
            status,
            content_type,
            body,
            from_cache: true,
        });
    }

    // 4. MISS: forwarding al origen
    let response = fetch_from_origin(client, url).await?;

    // 5. Guardar en caché si es cacheable
    if is_cacheable(response.status, &response.content_type) {
        cache
            .put(&key, &response.body, &response.content_type, response.status)
            .await
            .map_err(ProxyError::Cache)?;
    }

    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthManager;

    fn make_auth() -> AuthManager {
        let mut auth = AuthManager::new(3600);
        auth.register_api_key("valid-key", "user1");
        auth.register_user("user1", "pass123");
        auth
    }

    #[test]
    fn test_is_cacheable_200_html() {
        assert!(is_cacheable(200, "text/html"));
    }

    #[test]
    fn test_is_cacheable_200_json() {
        assert!(!is_cacheable(200, "application/json"));
    }

    #[test]
    fn test_is_cacheable_404() {
        assert!(!is_cacheable(404, "text/html"));
    }

    #[test]
    fn test_is_cacheable_301() {
        assert!(is_cacheable(301, "text/html"));
    }

    #[test]
    fn test_is_cacheable_500() {
        assert!(!is_cacheable(500, "text/html"));
    }

    #[test]
    fn test_build_cache_key_normalizes() {
        assert_eq!(
            build_cache_key("HTTP://Example.COM/page/"),
            "http://example.com/page"
        );
    }

    #[test]
    fn test_build_cache_key_no_trailing_slash() {
        assert_eq!(
            build_cache_key("http://example.com/"),
            "http://example.com"
        );
    }

    #[test]
    fn test_validate_url_http() {
        assert!(validate_url("http://example.com").is_ok());
    }

    #[test]
    fn test_validate_url_https() {
        assert!(validate_url("https://example.com").is_ok());
    }

    #[test]
    fn test_validate_url_invalid() {
        assert!(validate_url("ftp://example.com").is_err());
        assert!(validate_url("example.com").is_err());
        assert!(validate_url("").is_err());
    }

    #[test]
    fn test_extract_auth_api_key() {
        let method = extract_auth(Some("my-api-key"), None);
        assert_eq!(method, AuthMethod::ApiKey("my-api-key".to_string()));
    }

    #[test]
    fn test_extract_auth_session() {
        let method = extract_auth(None, Some("my-session-token"));
        assert_eq!(method, AuthMethod::SessionToken("my-session-token".to_string()));
    }

    #[test]
    fn test_extract_auth_none() {
        let method = extract_auth(None, None);
        assert_eq!(method, AuthMethod::None);
    }

    #[test]
    fn test_extract_auth_prefers_api_key() {
        let method = extract_auth(Some("api-key"), Some("session-token"));
        assert_eq!(method, AuthMethod::ApiKey("api-key".to_string()));
    }

    #[test]
    fn test_validate_auth_valid_api_key() {
        let auth = make_auth();
        let method = AuthMethod::ApiKey("valid-key".to_string());
        assert!(validate_auth(&method, &auth).is_ok());
    }

    #[test]
    fn test_validate_auth_invalid_api_key() {
        let auth = make_auth();
        let method = AuthMethod::ApiKey("wrong-key".to_string());
        assert!(validate_auth(&method, &auth).is_err());
    }

    #[test]
    fn test_validate_auth_none_is_unauthorized() {
        let auth = make_auth();
        assert!(validate_auth(&AuthMethod::None, &auth).is_err());
    }

    #[test]
    fn test_validate_auth_valid_session() {
        let mut auth = make_auth();
        let token = auth.login("user1", "pass123").unwrap();
        let method = AuthMethod::SessionToken(token);
        assert!(validate_auth(&method, &auth).is_ok());
    }
}
