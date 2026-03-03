use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::runtime::config_files::profile_dir_path;

const DEFAULT_SKILLS_REGISTRY_URL: &str = "https://skills.sh";
const SKILLS_REGISTRY_URL_ENV: &str = "BEST_CLAW_SKILLS_REGISTRY_URL";
const SKILLS_SEARCH_LIMIT_DEFAULT: u32 = 5;
const SKILLS_SEARCH_LIMIT_MIN: u32 = 1;
const SKILLS_SEARCH_LIMIT_MAX: u32 = 20;
const SKILLS_SEARCH_CACHE_TTL_SECS: u64 = 300;
const SKILLS_SEARCH_CACHE_MAX_ENTRIES: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct RegistrySkill {
    pub name: String,
    pub version: Option<String>,
    pub author: Option<String>,
    pub summary: Option<String>,
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedSearchEntry {
    query: String,
    limit: u32,
    timestamp: u64,
    results: Vec<RegistrySkill>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct CachedSearchStore {
    entries: Vec<CachedSearchEntry>,
}

fn clamp_limit(limit: u32) -> u32 {
    limit.clamp(SKILLS_SEARCH_LIMIT_MIN, SKILLS_SEARCH_LIMIT_MAX)
}

fn cache_file_path() -> Result<PathBuf, String> {
    Ok(profile_dir_path()?.join("skills-search-cache.json"))
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or_default()
}

fn load_cache_store() -> CachedSearchStore {
    let Ok(path) = cache_file_path() else {
        return CachedSearchStore::default();
    };
    let Ok(content) = fs::read_to_string(path) else {
        return CachedSearchStore::default();
    };
    serde_json::from_str::<CachedSearchStore>(&content).unwrap_or_default()
}

fn write_cache_store(store: &CachedSearchStore) {
    let Ok(path) = cache_file_path() else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    if let Ok(content) = serde_json::to_string(store) {
        let _ = fs::write(path, content);
    }
}

fn load_cached_results(query: &str, limit: u32) -> Option<Vec<RegistrySkill>> {
    let store = load_cache_store();
    let now = now_epoch_secs();
    store.entries.into_iter().find_map(|entry| {
        if entry.query != query || entry.limit != limit {
            return None;
        }
        if now.saturating_sub(entry.timestamp) > SKILLS_SEARCH_CACHE_TTL_SECS {
            return None;
        }
        Some(entry.results)
    })
}

fn store_cached_results(query: &str, limit: u32, results: &[RegistrySkill]) {
    let mut store = load_cache_store();
    let timestamp = now_epoch_secs();
    store
        .entries
        .retain(|entry| !(entry.query == query && entry.limit == limit));
    store.entries.insert(
        0,
        CachedSearchEntry {
            query: query.to_string(),
            limit,
            timestamp,
            results: results.to_vec(),
        },
    );
    if store.entries.len() > SKILLS_SEARCH_CACHE_MAX_ENTRIES {
        store.entries.truncate(SKILLS_SEARCH_CACHE_MAX_ENTRIES);
    }
    write_cache_store(&store);
}

fn string_field(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn map_registry_skill(entry: &serde_json::Value) -> Option<RegistrySkill> {
    let name = string_field(entry, "name")
        .or_else(|| string_field(entry, "slug"))
        .or_else(|| string_field(entry, "id"))?;
    Some(RegistrySkill {
        name,
        version: string_field(entry, "version"),
        author: string_field(entry, "author").or_else(|| string_field(entry, "owner")),
        summary: string_field(entry, "summary").or_else(|| string_field(entry, "description")),
        source_url: string_field(entry, "source")
            .or_else(|| string_field(entry, "url"))
            .or_else(|| string_field(entry, "source_url")),
    })
}

fn extract_results(json: &serde_json::Value) -> Vec<RegistrySkill> {
    let items = json
        .get("skills")
        .and_then(|value| value.as_array())
        .or_else(|| json.get("results").and_then(|value| value.as_array()))
        .or_else(|| json.as_array())
        .cloned()
        .unwrap_or_default();
    items
        .iter()
        .filter_map(map_registry_skill)
        .collect::<Vec<RegistrySkill>>()
}

fn skills_registry_base_url() -> String {
    std::env::var(SKILLS_REGISTRY_URL_ENV)
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_SKILLS_REGISTRY_URL.to_string())
}

fn build_search_url(query: &str, limit: u32) -> Result<reqwest::Url, String> {
    let base = skills_registry_base_url();
    let mut url = reqwest::Url::parse(&format!("{base}/api/search"))
        .map_err(|err| format!("invalid skills registry url: {err}"))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("q", query);
        pairs.append_pair("limit", &limit.to_string());
    }
    Ok(url)
}

async fn fetch_registry_results_async(
    query: &str,
    limit: u32,
) -> Result<Vec<RegistrySkill>, String> {
    let url = build_search_url(query, limit)?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .map_err(|err| format!("failed creating request client: {err}"))?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|err| format!("request error: {err}"))?;
    if !response.status().is_success() {
        return Err(format!("registry returned status {}", response.status()));
    }
    let json: serde_json::Value = response
        .json()
        .await
        .map_err(|err| format!("invalid registry response: {err}"))?;
    Ok(extract_results(&json))
}

fn fetch_registry_results(query: &str, limit: u32) -> Result<Vec<RegistrySkill>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("failed creating tokio runtime: {err}"))?;
    runtime.block_on(fetch_registry_results_async(query, limit))
}

pub(crate) fn search_registry_skills(
    query: &str,
    limit: Option<u32>,
) -> Result<Vec<RegistrySkill>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err("query is required".to_string());
    }
    let bounded_limit = clamp_limit(limit.unwrap_or(SKILLS_SEARCH_LIMIT_DEFAULT));
    if let Some(cached) = load_cached_results(trimmed, bounded_limit) {
        return Ok(cached);
    }
    let results = fetch_registry_results(trimmed, bounded_limit)?;
    store_cached_results(trimmed, bounded_limit, &results);
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::{RegistrySkill, extract_results};

    #[test]
    fn extract_results_supports_results_array_shape() {
        let json = serde_json::json!({
            "results": [
                {
                    "name": "find-skills",
                    "version": "1",
                    "summary": "search helper",
                    "source": "https://skills.sh/vercel-labs/skills/find-skills"
                }
            ]
        });
        let skills = extract_results(&json);
        assert_eq!(
            skills,
            vec![RegistrySkill {
                name: "find-skills".to_string(),
                version: Some("1".to_string()),
                author: None,
                summary: Some("search helper".to_string()),
                source_url: Some("https://skills.sh/vercel-labs/skills/find-skills".to_string()),
            }]
        );
    }

    #[test]
    fn extract_results_supports_skills_array_shape() {
        let json = serde_json::json!({
            "skills": [
                {
                    "slug": "calendar",
                    "description": "calendar helper",
                    "url": "https://skills.sh/acme/skills/calendar"
                }
            ]
        });
        let skills = extract_results(&json);
        assert_eq!(
            skills,
            vec![RegistrySkill {
                name: "calendar".to_string(),
                version: None,
                author: None,
                summary: Some("calendar helper".to_string()),
                source_url: Some("https://skills.sh/acme/skills/calendar".to_string()),
            }]
        );
    }
}
