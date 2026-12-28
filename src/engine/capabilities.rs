use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use aria2_ws::response::Version;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Default)]
pub struct EngineCapabilities {
    pub version: Option<String>,
    pub enabled_features: HashSet<String>,
    unsupported_options: Arc<Mutex<HashSet<String>>>,
}

impl EngineCapabilities {
    pub(crate) fn from_version(v: &Version) -> Self {
        Self::new(Some(v.version.clone()), v.enabled_features.iter().cloned())
    }

    pub(crate) fn new(version: Option<String>, features: impl IntoIterator<Item = String>) -> Self {
        Self {
            version,
            enabled_features: features.into_iter().collect(),
            unsupported_options: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub(crate) fn version_major(&self) -> Option<u32> {
        parse_version_major(self.version.as_deref()?)
    }

    pub(crate) fn supports_legacy_bt_metadata_only(&self) -> bool {
        self.version_major().is_some_and(|major| major < 3)
    }

    pub(crate) fn has_feature(&self, feature: &str) -> bool {
        self.enabled_features
            .iter()
            .any(|known| known.eq_ignore_ascii_case(feature))
    }

    fn features_known(&self) -> bool {
        !self.enabled_features.is_empty()
    }

    pub(crate) fn note_unsupported_option(&self, key: &str) {
        self.unsupported_options
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.to_string());
    }

    pub(crate) fn filter_global_options(&self, map: &mut Map<String, Value>) {
        if self.features_known() {
            let no_bt = !self.has_feature("BitTorrent");
            let no_metalink = !self.has_feature("Metalink");
            if no_bt || no_metalink {
                map.retain(|key, _| {
                    let key = key.to_ascii_lowercase();
                    let bt_option = key.starts_with("bt-")
                        || key.starts_with("seed-")
                        || key == "enable-dht"
                        || key == "enable-peer-exchange"
                        || key == "follow-torrent";
                    let metalink_option = key == "follow-metalink";
                    !(no_bt && bt_option || no_metalink && metalink_option)
                });
            }
        }
        if self.version_major().is_some_and(|major| major >= 3) {
            map.remove("bt-metadata-only");
            map.remove("bt-save-metadata");
        }
        let unsupported = self
            .unsupported_options
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !unsupported.is_empty() {
            map.retain(|key, _| !unsupported.contains(key));
        }
    }
}

pub(crate) fn unknown_option_from_error(message: &str) -> Option<String> {
    let lower = message.to_ascii_lowercase();
    let idx = lower.find("unknown option")?;
    let rest = message[idx + "unknown option".len()..].trim_start();
    let rest = rest.strip_prefix(':').unwrap_or(rest).trim_start();
    let key: String = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, ',' | ';' | ')' | '}'))
        .collect();
    let key = key
        .trim_matches(|c| matches!(c, '"' | '\'' | '`' | '.' | ':'))
        .trim_start_matches('-')
        .to_string();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

fn parse_version_major(version: &str) -> Option<u32> {
    version
        .trim()
        .trim_start_matches(['v', 'V'])
        .split('.')
        .next()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unknown_option_from_rpc_error() {
        assert_eq!(
            unknown_option_from_error("aria2 responsed error: code 1: Unknown option: disk-cache"),
            Some("disk-cache".to_string())
        );
        assert_eq!(
            unknown_option_from_error("Unknown option: \"bt-metadata-only\""),
            Some("bt-metadata-only".to_string())
        );
        assert_eq!(
            unknown_option_from_error("Unknown option: --disk-cache"),
            Some("disk-cache".to_string())
        );
        assert_eq!(unknown_option_from_error("some other failure"), None);
    }

    #[test]
    fn filters_options_by_age_feature_and_cached_unsupported() {
        let caps = EngineCapabilities::new(
            Some("3.1.5".to_string()),
            ["HTTP", "HTTPS"].into_iter().map(str::to_string),
        );
        let mut map = Map::new();
        for key in [
            "max-concurrent-downloads",
            "bt-tracker",
            "seed-ratio",
            "enable-dht",
            "follow-metalink",
            "bt-metadata-only",
            "disk-cache",
        ] {
            map.insert(key.to_string(), Value::String("1".to_string()));
        }
        caps.note_unsupported_option("disk-cache");
        caps.filter_global_options(&mut map);
        assert!(map.contains_key("max-concurrent-downloads"));
        for removed in [
            "bt-tracker",
            "seed-ratio",
            "enable-dht",
            "follow-metalink",
            "bt-metadata-only",
            "disk-cache",
        ] {
            assert!(!map.contains_key(removed), "{removed} should be filtered");
        }
        assert_eq!(caps.version_major(), Some(3));
    }

    #[test]
    fn keeps_bt_options_when_features_report_bit_torrent() {
        let caps = EngineCapabilities::new(
            Some("3.1.5".to_string()),
            ["HTTP", "BitTorrent", "Metalink"]
                .into_iter()
                .map(str::to_string),
        );
        let mut map = Map::new();
        map.insert("bt-tracker".to_string(), Value::String("x".to_string()));
        map.insert(
            "follow-metalink".to_string(),
            Value::String("true".to_string()),
        );
        caps.filter_global_options(&mut map);
        assert!(map.contains_key("bt-tracker"));
        assert!(map.contains_key("follow-metalink"));
    }
}
