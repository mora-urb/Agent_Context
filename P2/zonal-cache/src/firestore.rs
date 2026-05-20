use serde::{Deserialize, Serialize};
use tracing::{info, error, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheConfigDoc {
    pub max_size_bytes: u64,
    pub ttl_seconds: u64,
    pub policy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DomainConfigDoc {
    pub owner_uid: String,
    pub verified: bool,
    pub zone: String,
    pub cache_policy: Option<String>,
    pub cache_ttl: Option<u64>,
    pub max_size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeyDoc {
    pub user_id: String,
    pub active: bool,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserDoc {
    pub email: String,
    pub api_keys: Vec<String>,
    pub created_at: u64,
}

pub struct FirestoreClient {
    project_id: String,
    db: Option<firestore::FirestoreDb>,
}

impl FirestoreClient {
    pub async fn new(project_id: &str) -> Self {
        match firestore::FirestoreDb::new(project_id).await {
            Ok(db) => {
                info!("Conexión a Firestore establecida: {}", project_id);
                Self {
                    project_id: project_id.to_string(),
                    db: Some(db),
                }
            }
            Err(e) => {
                error!("No se pudo conectar a Firestore: {}", e);
                Self {
                    project_id: project_id.to_string(),
                    db: None,
                }
            }
        }
    }

    pub async fn get_cache_config(&self) -> Result<CacheConfigDoc, String> {
        let db = self.db.as_ref().ok_or("Firestore no disponible")?;

        let doc: Option<CacheConfigDoc> = db
            .fluent()
            .select()
            .by_id_in("cache-config")
            .obj()
            .one("default")
            .await
            .map_err(|e| format!("Error leyendo cache-config: {}", e))?;

        doc.ok_or_else(|| "Documento 'default' no encontrado en cache-config".to_string())
    }

    pub async fn get_domain_config(&self, domain: &str) -> Result<DomainConfigDoc, String> {
        let db = self.db.as_ref().ok_or("Firestore no disponible")?;

        let doc: Option<DomainConfigDoc> = db
            .fluent()
            .select()
            .by_id_in("domains")
            .obj()
            .one(domain)
            .await
            .map_err(|e| format!("Error leyendo domain {}: {}", domain, e))?;

        doc.ok_or_else(|| format!("Dominio '{}' no encontrado", domain))
    }

    pub async fn get_api_key(&self, api_key: &str) -> Result<ApiKeyDoc, String> {
        let db = self.db.as_ref().ok_or("Firestore no disponible")?;

        let doc: Option<ApiKeyDoc> = db
            .fluent()
            .select()
            .by_id_in("api-keys")
            .obj()
            .one(api_key)
            .await
            .map_err(|e| format!("Error leyendo api-key: {}", e))?;

        doc.ok_or_else(|| "API key no encontrada".to_string())
    }

    pub fn is_connected(&self) -> bool {
        self.db.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cache_config_serialization() {
        let config = CacheConfigDoc {
            max_size_bytes: 1000,
            ttl_seconds: 3600,
            policy: "LRU".to_string(),
        };
        let json = serde_json::to_string(&config).unwrap();
        let deserialized: CacheConfigDoc = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.policy, "LRU");
        assert_eq!(deserialized.max_size_bytes, 1000);
    }

    #[test]
    fn test_domain_config_serialization() {
        let config = DomainConfigDoc {
            owner_uid: "user123".to_string(),
            verified: true,
            zone: "us-central1".to_string(),
            cache_policy: Some("LFU".to_string()),
            cache_ttl: Some(7200),
            max_size_bytes: Some(5242880),
        };
        let json = serde_json::to_string(&config).unwrap();
        let deserialized: DomainConfigDoc = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.owner_uid, "user123");
        assert!(deserialized.verified);
        assert_eq!(deserialized.cache_policy, Some("LFU".to_string()));
    }

    #[test]
    fn test_api_key_serialization() {
        let doc = ApiKeyDoc {
            user_id: "admin".to_string(),
            active: true,
            created_at: 0,
        };
        let json = serde_json::to_string(&doc).unwrap();
        let deserialized: ApiKeyDoc = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.user_id, "admin");
        assert!(deserialized.active);
    }

    #[test]
    fn test_cache_config_default_policy() {
        let config = CacheConfigDoc {
            max_size_bytes: 104857600,
            ttl_seconds: 3600,
            policy: "LRU".to_string(),
        };
        let valid = ["LRU", "LFU", "FIFO", "MRU", "RANDOM"];
        assert!(valid.contains(&config.policy.as_str()));
    }

    #[test]
    fn test_domain_config_optional_fields() {
        let config = DomainConfigDoc {
            owner_uid: "user".to_string(),
            verified: false,
            zone: "us-central1".to_string(),
            cache_policy: None,
            cache_ttl: None,
            max_size_bytes: None,
        };
        assert!(config.cache_policy.is_none());
        assert!(config.cache_ttl.is_none());
        assert!(config.max_size_bytes.is_none());
    }
}
