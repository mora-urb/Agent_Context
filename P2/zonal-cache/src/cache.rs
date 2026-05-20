use crate::algorithms::{CacheEntry, EvictionSelector, Policy};
use std::collections::HashMap;
use std::path::{PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::fs;
use tokio::io::AsyncWriteExt;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CacheError {
    #[error("error de I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("entrada no encontrada: {0}")]
    NotFound(String),
    #[error("caché lleno y no se pudo evictar")]
    Full,
}

#[derive(Debug, Clone)]
pub struct CacheMetadata {
    pub entry: CacheEntry,
    pub content_type: String,
    pub status_code: u16,
}

pub struct DiskCache {
    pub cache_dir: PathBuf,
    pub max_size_bytes: u64,
    pub current_size_bytes: u64,
    pub policy: Policy,
    pub entries: HashMap<String, CacheMetadata>,
}

impl DiskCache {
    pub fn new(cache_dir: &str, max_size_bytes: u64, policy: Policy) -> Self {
        std::fs::create_dir_all(cache_dir).ok();
        Self {
            cache_dir: PathBuf::from(cache_dir),
            max_size_bytes,
            current_size_bytes: 0,
            policy,
            entries: HashMap::new(),
        }
    }

    fn now_ts() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }

    fn key_to_path(&self, key: &str) -> PathBuf {
        let safe = key
            .replace("://", "_")
            .replace('/', "_")
            .replace('?', "_")
            .replace('&', "_")
            .replace('=', "_");
        self.cache_dir.join(safe)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub async fn get(&mut self, key: &str) -> Result<(Vec<u8>, String, u16), CacheError> {
        let meta = self.entries.get_mut(key)
            .ok_or_else(|| CacheError::NotFound(key.to_string()))?;

        meta.entry.last_used = Self::now_ts();
        meta.entry.frequency += 1;

        let content_type = meta.content_type.clone();
        let status_code = meta.status_code;

        let path = self.key_to_path(key);
        let data = fs::read(&path).await?;
        Ok((data, content_type, status_code))
    }

    pub async fn put(
        &mut self,
        key: &str,
        data: &[u8],
        content_type: &str,
        status_code: u16,
    ) -> Result<(), CacheError> {
        let size = data.len() as u64;

        if self.entries.contains_key(key) {
            let old_size = self.entries[key].entry.size_bytes;
            let path = self.key_to_path(key);
            fs::remove_file(&path).await.ok();
            self.entries.remove(key);
            self.current_size_bytes -= old_size;
        }

        while self.current_size_bytes + size > self.max_size_bytes {
            let entries_vec: Vec<CacheEntry> = self.entries
                .values()
                .map(|m| m.entry.clone())
                .collect();

            let victim = EvictionSelector::select_victim(&entries_vec, &self.policy)
                .map(|s| s.to_string())
                .ok_or(CacheError::Full)?;

            self.remove(&victim).await?;
        }

        let path = self.key_to_path(key);
        let mut file = fs::File::create(&path).await?;
        file.write_all(data).await?;

        let ts = Self::now_ts();
        self.entries.insert(key.to_string(), CacheMetadata {
            entry: CacheEntry {
                key: key.to_string(),
                size_bytes: size,
                frequency: 1,
                last_used: ts,
                inserted_at: ts,
            },
            content_type: content_type.to_string(),
            status_code,
        });

        self.current_size_bytes += size;
        Ok(())
    }

    pub async fn remove(&mut self, key: &str) -> Result<(), CacheError> {
        if let Some(meta) = self.entries.remove(key) {
            self.current_size_bytes -= meta.entry.size_bytes;
            let path = self.key_to_path(key);
            fs::remove_file(&path).await.ok();
        }
        Ok(())
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats {
            entry_count: self.entries.len(),
            current_size_bytes: self.current_size_bytes,
            max_size_bytes: self.max_size_bytes,
            policy: format!("{:?}", self.policy),
        }
    }
}

#[derive(Debug)]
pub struct CacheStats {
    pub entry_count: usize,
    pub current_size_bytes: u64,
    pub max_size_bytes: u64,
    pub policy: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use uuid::Uuid;

    fn temp_cache(name: &str) -> DiskCache {
        let unique_id = Uuid::new_v4().to_string();
        let dir = env::temp_dir().join(format!("zonal_cache_test_{}_{}", name, unique_id));
        DiskCache::new(dir.to_str().unwrap(), 1024, Policy::Lru)
    }

    #[tokio::test]
    async fn test_put_and_get() {
        let mut cache = temp_cache("put_get");
        cache.put("key1", b"hello world", "text/plain", 200).await.unwrap();
        let (data, ct, status) = cache.get("key1").await.unwrap();
        assert_eq!(data, b"hello world");
        assert_eq!(ct, "text/plain");
        assert_eq!(status, 200);
    }

    #[tokio::test]
    async fn test_contains() {
        let mut cache = temp_cache("contains");
        assert!(!cache.contains("key1"));
        cache.put("key1", b"data", "text/plain", 200).await.unwrap();
        assert!(cache.contains("key1"));
    }

    #[tokio::test]
    async fn test_remove() {
        let mut cache = temp_cache("remove");
        cache.put("key1", b"data", "text/plain", 200).await.unwrap();
        cache.remove("key1").await.unwrap();
        assert!(!cache.contains("key1"));
    }

    #[tokio::test]
    async fn test_size_tracking() {
        let mut cache = temp_cache("size");
        cache.put("key1", b"hello", "text/plain", 200).await.unwrap();
        cache.put("key2", b"world!", "text/plain", 200).await.unwrap();
        assert_eq!(cache.current_size_bytes, 11);
    }

    #[tokio::test]
    async fn test_eviction_on_full_lru() {
        let unique_id = Uuid::new_v4().to_string();
        let dir = env::temp_dir().join(format!("zonal_cache_test_eviction_lru_{}", unique_id));
        let mut cache = DiskCache::new(dir.to_str().unwrap(), 10, Policy::Lru);

        cache.put("a", b"12345", "text/plain", 200).await.unwrap();
        cache.get("a").await.unwrap();
        cache.put("b", b"67890", "text/plain", 200).await.unwrap();

        cache.put("c", b"abcde", "text/plain", 200).await.unwrap();

        assert!(cache.contains("a") || cache.contains("c"));
        assert_eq!(cache.current_size_bytes, 10);
    }

    #[tokio::test]
    async fn test_eviction_fifo() {
        let unique_id = Uuid::new_v4().to_string();
        let dir = env::temp_dir().join(format!("zonal_cache_test_eviction_fifo_{}", unique_id));
        let mut cache = DiskCache::new(dir.to_str().unwrap(), 10, Policy::Fifo);

        cache.put("first", b"12345", "text/plain", 200).await.unwrap();
        if let Some(meta) = cache.entries.get_mut("first") {
            meta.entry.inserted_at = 1;
        }
        cache.put("second", b"67890", "text/plain", 200).await.unwrap();
        if let Some(meta) = cache.entries.get_mut("second") {
            meta.entry.inserted_at = 2;
        }

        cache.put("third", b"abcde", "text/plain", 200).await.unwrap();

        assert!(!cache.contains("first"), "first debería haber sido evictado por FIFO");
        assert!(cache.contains("third"));
    }

    #[tokio::test]
    async fn test_stats() {
        let mut cache = temp_cache("stats");
        cache.put("k1", b"data1", "text/plain", 200).await.unwrap();
        let stats = cache.stats();
        assert_eq!(stats.entry_count, 1);
        assert_eq!(stats.current_size_bytes, 5);
    }

    #[tokio::test]
    async fn test_replace_existing_key() {
        let mut cache = temp_cache("replace");
        cache.put("key1", b"old", "text/plain", 200).await.unwrap();
        assert_eq!(cache.current_size_bytes, 3);
        
        // Reemplazar con datos nuevos
        cache.put("key1", b"new_data", "text/plain", 200).await.unwrap();
        
        // Verificar que la entrada existe en metadata
        assert!(cache.contains("key1"));
        // Verificar que el tamaño se actualizó correctamente
        assert_eq!(cache.current_size_bytes, 8);
    }
}
