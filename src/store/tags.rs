use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TagEntry {
    pub path: String,
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct TagData {
    version: u32,
    entries: Vec<TagEntry>,
}

pub struct TagStore {
    data: TagData,
    file_path: PathBuf,
}

impl TagStore {
    pub fn load() -> Self {
        let file_path = Self::storage_path();
        let mut data = if file_path.exists() {
            match std::fs::read_to_string(&file_path) {
                Ok(json) => serde_json::from_str(&json).unwrap_or(TagData {
                    version: 1,
                    entries: vec![],
                }),
                Err(_) => TagData {
                    version: 1,
                    entries: vec![],
                },
            }
        } else {
            TagData {
                version: 1,
                entries: vec![],
            }
        };
        // 既存エントリのパスを正規化（\\?\ プレフィックス除去）
        for entry in &mut data.entries {
            entry.path = crate::normalize_path(&entry.path);
        }
        Self { data, file_path }
    }

    pub fn reload(&mut self) {
        if self.file_path.exists() {
            if let Ok(json) = std::fs::read_to_string(&self.file_path) {
                if let Ok(data) = serde_json::from_str(&json) {
                    self.data = data;
                }
            }
        }
    }

    fn save(&self) {
        if let Some(parent) = self.file_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let tmp = self.file_path.with_extension("tmp");
        if let Ok(json) = serde_json::to_string_pretty(&self.data) {
            if std::fs::write(&tmp, &json).is_ok() {
                std::fs::rename(&tmp, &self.file_path).ok();
            }
        }
    }

    fn storage_path() -> PathBuf {
        let base = if cfg!(target_os = "macos") {
            dirs::config_dir().unwrap_or_else(|| PathBuf::from("."))
        } else if cfg!(target_os = "windows") {
            dirs::data_dir().unwrap_or_else(|| PathBuf::from("."))
        } else {
            dirs::config_dir().unwrap_or_else(|| PathBuf::from("."))
        };
        base.join("mdview").join("tags.json")
    }

    fn find_entry_mut(&mut self, path: &str) -> Option<&mut TagEntry> {
        self.data.entries.iter_mut().find(|e| e.path == path)
    }

    pub fn add_tag(&mut self, path: &str, tag: &str) {
        if let Some(entry) = self.find_entry_mut(path) {
            if !entry.tags.contains(&tag.to_string()) {
                entry.tags.push(tag.to_string());
            }
        } else {
            self.data.entries.push(TagEntry {
                path: path.to_string(),
                tags: vec![tag.to_string()],
                memo: None,
            });
        }
        self.save();
    }

    pub fn remove_tag(&mut self, path: &str, tag: &str) {
        if let Some(entry) = self.find_entry_mut(path) {
            entry.tags.retain(|t| t != tag);
            if entry.tags.is_empty() {
                self.data.entries.retain(|e| e.path != path);
            }
        }
        self.save();
    }

    pub fn get_tags(&self, path: &str) -> Vec<String> {
        self.data
            .entries
            .iter()
            .find(|e| e.path == path)
            .map(|e| e.tags.clone())
            .unwrap_or_default()
    }

    pub fn get_all_entries(&self) -> Vec<TagEntry> {
        self.data.entries.clone()
    }

    pub fn delete_entry(&mut self, path: &str) {
        self.data.entries.retain(|e| e.path != path);
        self.save();
    }

    pub fn set_memo(&mut self, path: &str, memo: Option<String>) {
        let memo = memo.filter(|m| !m.is_empty());
        if let Some(entry) = self.find_entry_mut(path) {
            entry.memo = memo;
            self.save();
        }
    }

    pub fn validate_paths(&self) -> Vec<(String, bool)> {
        self.data
            .entries
            .iter()
            .map(|e| (e.path.clone(), std::path::Path::new(&e.path).exists()))
            .collect()
    }

    pub fn get_all_unique_tags(&self) -> Vec<String> {
        let mut tags = std::collections::BTreeSet::new();
        for entry in &self.data.entries {
            for tag in &entry.tags {
                tags.insert(tag.clone());
            }
        }
        tags.into_iter().collect()
    }

    pub fn get_counts(&self) -> Vec<(String, usize)> {
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for entry in &self.data.entries {
            for tag in &entry.tags {
                *counts.entry(tag.clone()).or_insert(0) += 1;
            }
        }
        let mut result: Vec<(String, usize)> = counts.into_iter().collect();
        result.sort_by(|a, b| a.0.cmp(&b.0));
        result
    }
}
