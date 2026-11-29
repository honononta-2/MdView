use gpui::*;

use crate::store::history::{HistoryConfig, HistoryStore};
use crate::store::recent::RecentStore;
use crate::store::tags::TagStore;

/// 最近のファイル・タグ・履歴をまとめたエンティティ。ホームはこれを購読する
pub struct Library {
    recent: RecentStore,
    tags: TagStore,
    history: HistoryStore,
}

impl Library {
    pub fn load() -> Self {
        Self {
            recent: RecentStore::load(),
            tags: TagStore::load(),
            history: HistoryStore::load(),
        }
    }

    pub fn recent(&self) -> &RecentStore {
        &self.recent
    }

    pub fn tags(&self) -> &TagStore {
        &self.tags
    }

    pub fn history(&self) -> &HistoryStore {
        &self.history
    }

    // --- 購読者へ通知する変更 ---

    pub fn add_recent(&mut self, path: &str, title: &str, cx: &mut Context<Self>) {
        self.recent.add(path, title);
        cx.notify();
    }

    pub fn remove_recent(&mut self, path: &str, cx: &mut Context<Self>) {
        self.recent.remove(path);
        cx.notify();
    }

    pub fn add_tag(&mut self, path: &str, tag: &str, cx: &mut Context<Self>) {
        self.tags.add_tag(path, tag);
        cx.notify();
    }

    pub fn remove_tag(&mut self, path: &str, tag: &str, cx: &mut Context<Self>) {
        self.tags.remove_tag(path, tag);
        cx.notify();
    }

    pub fn set_memo(&mut self, path: &str, memo: Option<String>, cx: &mut Context<Self>) {
        self.tags.set_memo(path, memo);
        cx.notify();
    }

    pub fn delete_tag_entry(&mut self, path: &str, cx: &mut Context<Self>) {
        self.tags.delete_entry(path);
        cx.notify();
    }

    pub fn delete_history_file(&mut self, file_hash: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let res = self.history.delete_file(file_hash);
        if res.is_ok() {
            cx.notify();
        }
        res
    }

    // --- 通知しない変更 ---

    pub fn reload_tags(&mut self) {
        self.tags.reload();
    }

    pub fn start_tracking(&mut self, label: &str, content: &str, file_path: Option<&str>) {
        self.history.start_tracking(label, content, file_path);
    }

    pub fn stop_tracking(&mut self, label: &str) {
        self.history.stop_tracking(label);
    }

    pub fn record_change(&mut self, label: &str, content: &str, saved_path: Option<&str>, is_saved: bool) {
        self.history.record_change(label, content, saved_path, is_saved);
    }

    pub fn cleanup_old_entries(&mut self) {
        self.history.cleanup_old_entries();
    }

    pub fn delete_unsaved_entries(&mut self, file_hash: &str) -> Result<(), String> {
        self.history.delete_unsaved_entries(file_hash)
    }

    pub fn set_history_config(&mut self, config: HistoryConfig) {
        self.history.set_config(config);
    }
}
