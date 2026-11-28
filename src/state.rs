use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// ウィンドウごとのドキュメント状態で、IPC・監視スレッドとUIで共有する
pub struct WindowState {
    /// IPC用のインスタンスID
    pub instance_id: String,
    /// 現在のMarkdown本文
    pub current_content: String,
    /// 最後に保存した時点の本文でdirty判定の基準値
    pub saved_content: String,
    /// ドキュメントのタイトル
    pub title: String,
    /// 保存先のパス
    pub saved_path: Option<String>,
    /// 保存後に変更されたか
    pub dirty: bool,
    /// AIツールにパスを開示するか
    pub path_disclosure: bool,
}

impl WindowState {
    pub fn new(instance_id: String, title: String, content: String) -> Self {
        Self {
            instance_id,
            saved_content: content.clone(),
            current_content: content,
            title,
            saved_path: None,
            dirty: false,
            path_disclosure: false,
        }
    }
}

/// ウィンドウラベルからWindowStateへの対応表
pub type WindowStates = Arc<Mutex<HashMap<String, WindowState>>>;

/// バックグラウンドスレッドからUIスレッドへ送るイベント
pub enum UiEvent {
    /// 本文やタイトルが外部から更新された
    ContentUpdated {
        label: String,
        body: Option<String>,
        title: Option<String>,
    },
    /// 新しいドキュメントウィンドウを開く要求
    CreateWindow {
        id: Option<String>,
        file: Option<String>,
        body: Option<String>,
        title: Option<String>,
        reply: std::sync::mpsc::Sender<Result<String, String>>,
    },
}

/// バックグラウンドスレッドが共有状態とUIへの通知に使う窓口
#[derive(Clone)]
pub struct Bridge {
    pub states: WindowStates,
    tx: futures::channel::mpsc::UnboundedSender<UiEvent>,
}

impl Bridge {
    pub fn new(tx: futures::channel::mpsc::UnboundedSender<UiEvent>) -> Self {
        Self {
            states: Arc::new(Mutex::new(HashMap::new())),
            tx,
        }
    }

    /// 旧実装のemit_to互換で、content-updateをUIへ通知する
    pub fn emit_to(&self, label: &str, _event: &str, payload: serde_json::Value) -> Result<(), ()> {
        let body = payload.get("body").and_then(|v| v.as_str()).map(String::from);
        let title = payload.get("title").and_then(|v| v.as_str()).map(String::from);
        self.tx
            .unbounded_send(UiEvent::ContentUpdated {
                label: label.to_string(),
                body,
                title,
            })
            .map_err(|_| ())
    }

    /// UIスレッドにウィンドウ作成を依頼し、完了まで待つ
    pub fn create_window(
        &self,
        id: Option<String>,
        file: Option<String>,
        body: Option<String>,
        title: Option<String>,
    ) -> Result<String, String> {
        let (reply, rx) = std::sync::mpsc::channel();
        self.tx
            .unbounded_send(UiEvent::CreateWindow { id, file, body, title, reply })
            .map_err(|_| "UI is not running".to_string())?;
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .map_err(|_| "Timed out creating window".to_string())?
    }
}
