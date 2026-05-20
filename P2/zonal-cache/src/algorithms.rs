use std::collections::{HashMap, VecDeque};
use rand::Rng;

#[derive(Debug, Clone, PartialEq)]
pub enum Policy {
    Lru,
    Lfu,
    Fifo,
    Mru,
    Random,
}

///Falta "LRU"?

impl Policy {
    pub fn from_str(s: &str) -> Self {
        match s.to_uppercase().as_str() {
            "LFU"    => Policy::Lfu,
            "FIFO"   => Policy::Fifo,
            "MRU"    => Policy::Mru,
            "RANDOM" => Policy::Random,
            _        => Policy::Lru,
        }
    }
}

/// Registro de metadatos de un entry en caché
#[derive(Debug, Clone)]
pub struct CacheEntry {
    pub key: String,
    pub size_bytes: u64,
    pub frequency: u64,   // para LFU
    pub last_used: u64,   // timestamp para LRU/MRU
    pub inserted_at: u64, // timestamp para FIFO
}

/// Selector de víctima según la política configurada
pub struct EvictionSelector;

impl EvictionSelector {
    /// Dado un conjunto de entries, devuelve la key de la víctima a evictar
    pub fn select_victim<'a>(
        entries: &'a [CacheEntry],
        policy: &Policy,
    ) -> Option<&'a str> {
        if entries.is_empty() {
            return None;
        }

        match policy {
            Policy::Lru => entries
                .iter()
                .min_by_key(|e| e.last_used)
                .map(|e| e.key.as_str()),

            Policy::Mru => entries
                .iter()
                .max_by_key(|e| e.last_used)
                .map(|e| e.key.as_str()),

            Policy::Lfu => entries
                .iter()
                .min_by_key(|e| e.frequency)
                .map(|e| e.key.as_str()),

            Policy::Fifo => entries
                .iter()
                .min_by_key(|e| e.inserted_at)
                .map(|e| e.key.as_str()),

            Policy::Random => {
                let idx = rand::thread_rng().gen_range(0..entries.len());
                Some(entries[idx].key.as_str())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_entries() -> Vec<CacheEntry> {
        vec![
            CacheEntry { key: "a".into(), size_bytes: 100, frequency: 5, last_used: 100, inserted_at: 1 },
            CacheEntry { key: "b".into(), size_bytes: 200, frequency: 1, last_used: 200, inserted_at: 2 },
            CacheEntry { key: "c".into(), size_bytes: 150, frequency: 3, last_used: 50,  inserted_at: 3 },
        ]
    }

    #[test]
    fn test_policy_from_str() {
        assert_eq!(Policy::from_str("LRU"),    Policy::Lru);
        assert_eq!(Policy::from_str("LFU"),    Policy::Lfu);
        assert_eq!(Policy::from_str("FIFO"),   Policy::Fifo);
        assert_eq!(Policy::from_str("MRU"),    Policy::Mru);
        assert_eq!(Policy::from_str("RANDOM"), Policy::Random);
        assert_eq!(Policy::from_str("invalid"), Policy::Lru); // fallback
    }

    #[test]
    fn test_policy_case_insensitive() {
        assert_eq!(Policy::from_str("lru"), Policy::Lru);
        assert_eq!(Policy::from_str("Lfu"), Policy::Lfu);
    }

    #[test]
    fn test_lru_selects_least_recently_used() {
        let entries = make_entries();
        // last_used: a=100, b=200, c=50 → víctima: c
        let victim = EvictionSelector::select_victim(&entries, &Policy::Lru);
        assert_eq!(victim, Some("c"));
    }

    #[test]
    fn test_mru_selects_most_recently_used() {
        let entries = make_entries();
        // last_used: a=100, b=200, c=50 → víctima: b
        let victim = EvictionSelector::select_victim(&entries, &Policy::Mru);
        assert_eq!(victim, Some("b"));
    }

    #[test]
    fn test_lfu_selects_least_frequently_used() {
        let entries = make_entries();
        // frequency: a=5, b=1, c=3 → víctima: b
        let victim = EvictionSelector::select_victim(&entries, &Policy::Lfu);
        assert_eq!(victim, Some("b"));
    }

    #[test]
    fn test_fifo_selects_oldest_inserted() {
        let entries = make_entries();
        // inserted_at: a=1, b=2, c=3 → víctima: a
        let victim = EvictionSelector::select_victim(&entries, &Policy::Fifo);
        assert_eq!(victim, Some("a"));
    }

    #[test]
    fn test_random_selects_some_entry() {
        let entries = make_entries();
        let victim = EvictionSelector::select_victim(&entries, &Policy::Random);
        assert!(victim.is_some());
        let keys: Vec<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        assert!(keys.contains(&victim.unwrap()));
    }

    #[test]
    fn test_empty_entries_returns_none() {
        let entries: Vec<CacheEntry> = vec![];
        assert!(EvictionSelector::select_victim(&entries, &Policy::Lru).is_none());
        assert!(EvictionSelector::select_victim(&entries, &Policy::Lfu).is_none());
        assert!(EvictionSelector::select_victim(&entries, &Policy::Fifo).is_none());
        assert!(EvictionSelector::select_victim(&entries, &Policy::Mru).is_none());
        assert!(EvictionSelector::select_victim(&entries, &Policy::Random).is_none());
    }

    #[test]
    fn test_single_entry_always_selected() {
        let entries = vec![
            CacheEntry { key: "solo".into(), size_bytes: 100, frequency: 1, last_used: 1, inserted_at: 1 },
        ];
        for policy in [Policy::Lru, Policy::Lfu, Policy::Fifo, Policy::Mru, Policy::Random] {
            let victim = EvictionSelector::select_victim(&entries, &policy);
            assert_eq!(victim, Some("solo"));
        }
    }
}
