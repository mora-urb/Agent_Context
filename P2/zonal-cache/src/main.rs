mod algorithms;
mod auth;
mod cache;
mod config;
mod firestore;
mod proxy;

use config::Config;
use cache::DiskCache;
use auth::AuthManager;
use algorithms::Policy;
use firestore::FirestoreClient;
use proxy::{extract_auth, handle_proxy_request};
use tracing::{info, error, warn};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use http_body_util::BodyExt;
use std::sync::Arc;
use tokio::sync::Mutex;
use std::net::SocketAddr;
use reqwest::Client;

type SharedCache = Arc<Mutex<DiskCache>>;
type SharedAuth = Arc<Mutex<AuthManager>>;
type SharedClient = Arc<Client>;
type SharedFirestore = Arc<FirestoreClient>;

async fn handle_request(
    req: Request<hyper::body::Incoming>,
    cache: SharedCache,
    auth: SharedAuth,
    client: SharedClient,
    firestore: SharedFirestore,
) -> Result<Response<String>, hyper::Error> {
    let method = req.method().to_string();
    let path = req.uri().path().to_string();
    let headers = req.headers().clone();

    info!("Request: {} {}", method, path);

    // Health check
    if path == "/health" {
        let fs_status = if firestore.is_connected() { "connected" } else { "disconnected" };
        let json = serde_json::json!({
            "status": "ok",
            "firestore": fs_status
        });
        return Ok(Response::new(json.to_string()));
    }

    // Stats del caché
    if path == "/cache/stats" {
        let cache_guard = cache.lock().await;
        let stats = cache_guard.stats();
        let json = serde_json::json!({
            "entries": stats.entry_count,
            "current_size_bytes": stats.current_size_bytes,
            "max_size_bytes": stats.max_size_bytes,
            "policy": stats.policy
        });
        return Ok(Response::new(json.to_string()));
    }

    // Recargar config desde Firestore (GET /cache/reload)
    if method == "GET" && path == "/cache/reload" {
        match firestore.get_cache_config().await {
            Ok(config_doc) => {
                let mut cache_guard = cache.lock().await;
                cache_guard.max_size_bytes = config_doc.max_size_bytes;
                cache_guard.policy = Policy::from_str(&config_doc.policy);
                info!(
                    "Config recargada desde Firestore: {} bytes, política {}",
                    config_doc.max_size_bytes, config_doc.policy
                );
                let json = serde_json::json!({
                    "status": "reloaded",
                    "max_size_bytes": config_doc.max_size_bytes,
                    "policy": config_doc.policy,
                    "ttl_seconds": config_doc.ttl_seconds
                });
                return Ok(Response::new(json.to_string()));
            }
            Err(e) => {
                warn!("Error recargando config: {}", e);
                return Ok(Response::builder()
                    .status(StatusCode::SERVICE_UNAVAILABLE)
                    .body(format!("Error: {}", e))
                    .unwrap());
            }
        }
    }

    // Login (POST /auth/login)
    if method == "POST" && path == "/auth/login" {
        let body_bytes = req.into_body().collect().await
            .unwrap_or_default().to_bytes();
        let body_str = String::from_utf8_lossy(&body_bytes);

        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body_str) {
            if let (Some(user), Some(pass)) = (
                json.get("user").and_then(|v| v.as_str()),
                json.get("password").and_then(|v| v.as_str()),
            ) {
                let mut auth_guard = auth.lock().await;
                match auth_guard.login(user, pass) {
                    Ok(token) => {
                        let response = serde_json::json!({ "token": token });
                        return Ok(Response::new(response.to_string()));
                    }
                    Err(_) => {
                        return Ok(Response::builder()
                            .status(StatusCode::UNAUTHORIZED)
                            .body("Invalid credentials".to_string())
                            .unwrap());
                    }
                }
            }
        }
        return Ok(Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .body("Invalid request body".to_string())
            .unwrap());
    }

    // Proxy (GET /proxy?url=http://...)
    if method == "GET" && path == "/proxy" {
        let query = req.uri().query().unwrap_or("");
        let url = query
            .split('&')
            .find_map(|p| p.strip_prefix("url="))
            .unwrap_or("")
            .to_string();

        if url.is_empty() {
            return Ok(Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body("Falta parámetro url".to_string())
                .unwrap());
        }

        // Verificar API key contra Firestore si está disponible
        let api_key_header = headers
            .get("x-api-key")
            .and_then(|v| v.to_str().ok());

        if let Some(api_key) = api_key_header {
            if firestore.is_connected() {
                match firestore.get_api_key(api_key).await {
                    Ok(doc) if doc.active => {
                        // API key válida en Firestore — registrarla en AuthManager
                        let mut auth_guard = auth.lock().await;
                        auth_guard.register_api_key(api_key, &doc.user_id);
                    }
                    Ok(_) => {
                        return Ok(Response::builder()
                            .status(StatusCode::UNAUTHORIZED)
                            .body("API key inactiva".to_string())
                            .unwrap());
                    }
                    Err(_) => {
                        // Si no está en Firestore, usar AuthManager local
                        warn!("API key no encontrada en Firestore, usando auth local");
                    }
                }
            }
        }

        let session_header = headers
            .get("x-session-token")
            .and_then(|v| v.to_str().ok());

        let auth_method = extract_auth(api_key_header, session_header);
        let auth_guard = auth.lock().await;
        let mut cache_guard = cache.lock().await;

        // Si hay dominio en Firestore, aplicar su configuración
        if let Ok(parsed_url) = url.parse::<reqwest::Url>() {
            if let Some(domain) = parsed_url.host_str() {
                if firestore.is_connected() {
                    if let Ok(domain_config) = firestore.get_domain_config(domain).await {
                        if let Some(policy_str) = &domain_config.cache_policy {
                            cache_guard.policy = Policy::from_str(policy_str);
                        }
                        if let Some(max_size) = domain_config.max_size_bytes {
                            cache_guard.max_size_bytes = max_size;
                        }
                    }
                }
            }
        }

        match handle_proxy_request(
            &url,
            &auth_method,
            &auth_guard,
            &mut cache_guard,
            &client,
        ).await {
            Ok(proxy_resp) => {
                let from_cache = proxy_resp.from_cache;
                let body = String::from_utf8_lossy(&proxy_resp.body).to_string();
                info!(
                    "Proxy {} {} → {} bytes (cache: {})",
                    url, proxy_resp.status, proxy_resp.body.len(), from_cache
                );
                return Ok(Response::builder()
                    .status(proxy_resp.status)
                    .header("content-type", proxy_resp.content_type)
                    .header("x-cache", if from_cache { "HIT" } else { "MISS" })
                    .body(body)
                    .unwrap());
            }
            Err(e) => {
                warn!("Proxy error para {}: {}", url, e);
                let status = match &e {
                    proxy::ProxyError::Auth(_) => StatusCode::UNAUTHORIZED,
                    proxy::ProxyError::InvalidUrl(_) => StatusCode::BAD_REQUEST,
                    _ => StatusCode::BAD_GATEWAY,
                };
                return Ok(Response::builder()
                    .status(status)
                    .body(format!("Error: {}", e))
                    .unwrap());
            }
        }
    }

    Ok(Response::builder()
        .status(StatusCode::NOT_FOUND)
        .body("Endpoint no encontrado".to_string())
        .unwrap())
}

#[tokio::main]
async fn main() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("zonal_cache=info".parse().unwrap()),
        )
        .init();

    let config = Config::from_env();
    info!("Iniciando Zonal Cache en {}", config.listen_addr);

    // Conectar a Firestore
    let firestore = Arc::new(
        FirestoreClient::new(&config.firebase_project_id).await
    );

    // Cargar config inicial desde Firestore
    let (initial_policy, initial_max_size) = if firestore.is_connected() {
        match firestore.get_cache_config().await {
            Ok(cfg) => {
                info!("Config cargada desde Firestore: {} bytes, política {}",
                    cfg.max_size_bytes, cfg.policy);
                (cfg.policy, cfg.max_size_bytes)
            }
            Err(e) => {
                warn!("Error cargando config de Firestore, usando defaults: {}", e);
                (config.default_policy.clone(), config.max_cache_size_bytes)
            }
        }
    } else {
        warn!("Firestore no disponible, usando config local");
        (config.default_policy.clone(), config.max_cache_size_bytes)
    };

    let policy = Policy::from_str(&initial_policy);
    let cache = Arc::new(Mutex::new(DiskCache::new(
        &config.cache_dir,
        initial_max_size,
        policy,
    )));

    // Registrar API keys de arranque
    let mut auth_manager = AuthManager::new(3600);
    for (key, user) in &config.bootstrap_api_keys {
        auth_manager.register_api_key(key, user);
        info!("API key de arranque registrada para usuario: {}", user);
    }
    let auth = Arc::new(Mutex::new(auth_manager));

    let client = Arc::new(
        Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .expect("Error creando HTTP client")
    );

    let addr: SocketAddr = config.listen_addr.parse().unwrap_or_else(|e| {
        error!("Dirección inválida: {}", e);
        std::process::exit(1);
    });

    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap_or_else(|e| {
        error!("No se pudo hacer bind en {}: {}", addr, e);
        std::process::exit(1);
    });

    info!("Escuchando en {}", addr);

    loop {
        let (stream, _) = listener.accept().await.unwrap_or_else(|e| {
            error!("Accept error: {}", e);
            std::process::exit(1);
        });

        let cache_clone = cache.clone();
        let auth_clone = auth.clone();
        let client_clone = client.clone();
        let firestore_clone = firestore.clone();

        tokio::spawn(async move {
            let io = TokioIo::new(stream);
            let service = service_fn(move |req| {
                handle_request(
                    req,
                    cache_clone.clone(),
                    auth_clone.clone(),
                    client_clone.clone(),
                    firestore_clone.clone(),
                )
            });

            if let Err(e) = hyper::server::conn::http1::Builder::new()
                .serve_connection(io, service)
                .await
            {
                error!("Connection error: {}", e);
            }
        });
    }
}
