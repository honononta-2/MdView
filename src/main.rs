#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

mod actions;
mod app;
mod cli;
mod commands;
mod document;
mod export;
mod home;
mod icons;
mod ipc;
mod markdown;
mod menus;
mod pdf;
mod platform;
mod preview;
mod settings;
mod state;
mod store;
mod theme;
mod titlebar;
mod ui;
mod watcher;

use clap::Parser;

/// 正規化されたパスからWindowsの拡張パスプレフィックスを除去する
pub(crate) fn normalize_path(path: &str) -> String {
    dunce::simplified(std::path::Path::new(path))
        .to_string_lossy()
        .into_owned()
}

/// ファイルパスからインスタンスIDを作る
pub(crate) fn file_to_id(file: &str) -> String {
    let canonical = dunce::canonicalize(file).unwrap_or_else(|_| std::path::PathBuf::from(file));
    let path_str = canonical.to_string_lossy();
    let hash = store::stable_hash::fnv1a64(path_str.as_bytes());
    let name = std::path::Path::new(file)
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| "unknown".to_string())
        .to_lowercase()
        .replace('.', "-")
        .replace(' ', "-");
    format!("file-{}-{:016x}", name, hash)
}

pub(crate) fn rand_u16() -> u16 {
    let mut buf = [0u8; 2];
    getrandom::getrandom(&mut buf).expect("failed to generate random bytes");
    u16::from_le_bytes(buf)
}

/// 実行ファイルのパスから親方向に辿り、囲んでいる.appバンドルを探す
#[cfg(target_os = "macos")]
fn find_app_bundle(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut path = exe.to_path_buf();
    loop {
        if path.extension().map_or(false, |ext| ext == "app") {
            return Some(path);
        }
        if !path.pop() {
            return None;
        }
    }
}

/// 起動時にUIへ渡す最初のドキュメント
pub(crate) struct LaunchRequest {
    pub id: Option<String>,
    pub file: Option<String>,
    pub body: Option<String>,
    pub title: Option<String>,
}

fn main() {
    let mut args = cli::CliArgs::parse();

    // --body - / --content - は標準入力から読むため、デーモン化・IPC送信の前に読み取る
    let stdin_read = if args.body.as_deref() == Some("-") {
        use std::io::Read as _;
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .expect("mdview: failed to read stdin");
        args.body = Some(input);
        true
    } else if args.content.as_deref() == Some("-") {
        use std::io::Read as _;
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .expect("mdview: failed to read stdin");
        args.content = Some(input);
        false
    } else {
        false
    };

    // --body指定でIDがなければ自動生成して呼び出し元に知らせる
    if args.id.is_none() && args.body.is_some() && !args.foreground {
        let auto_id = format!("body-{:04x}", rand_u16());
        println!("{}", auto_id);
        args.id = Some(auto_id);
        args.auto_id = true;
    }

    // --idが指定された場合は既存インスタンスへの送信を試みる
    if let Some(ref id) = args.id {
        if !args.auto_id && ipc::send_to_existing(id, &args).is_ok() {
            return;
        }
    }

    // 既存インスタンスが必要な操作で相手がいなければエラー終了する
    if !args.query.is_empty()
        || args.grep.is_some()
        || args.lines.is_some()
        || args.delete.is_some()
        || args.insert.is_some()
        || args.replace.is_some()
    {
        eprintln!(
            "mdview: No instance found with id: {}",
            args.id.as_deref().unwrap_or("")
        );
        std::process::exit(2);
    }
    if args.list {
        ipc::list_instances();
        return;
    }

    // 既存のプライマリプロセスがあればウィンドウ作成を委譲する
    let file_arg = args.file.clone().or_else(|| args.file_pos.clone());
    if !args.foreground {
        if ipc::send_create_window(
            args.id.clone(),
            file_arg.clone(),
            args.body.clone(),
            args.title.clone(),
            args.auto_id,
        )
        .is_ok()
        {
            return;
        }
    }

    // ターミナルまたはパイプ入力から起動された場合はバックグラウンドで再起動して呼び出し元を解放する
    let should_daemonize = !args.foreground && {
        use std::io::IsTerminal;
        std::io::stdin().is_terminal() || args.body.is_some() || file_arg.is_some()
    };

    if should_daemonize {
        daemonize(&args, stdin_read);
        return;
    }

    let launch = LaunchRequest {
        id: args.id.clone(),
        file: file_arg,
        body: args.body.clone(),
        title: args.title.clone(),
    };
    app::run(launch);
}

/// 自身を--_foreground付きで再起動する
fn daemonize(args: &cli::CliArgs, stdin_read: bool) {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().expect("failed to get executable path");
    let mut child_args: Vec<String> = std::env::args().skip(1).collect();
    child_args.push("--_foreground".to_string());
    if args.auto_id || !std::env::args().any(|a| a == "--id") {
        if let Some(ref id) = args.id {
            child_args.push("--id".to_string());
            child_args.push(id.clone());
        }
    }

    #[cfg(target_os = "macos")]
    {
        // .appから起動するとDockに正しいアイコンが出るため、可能ならopen経由で起動する
        if !stdin_read {
            if let Some(bundle) = find_app_bundle(&exe) {
                let mut cmd = Command::new("open");
                cmd.arg("-n").arg("-a").arg(&bundle).arg("--args");
                cmd.args(&child_args);
                cmd.stdout(Stdio::null()).stderr(Stdio::null()).stdin(Stdio::null());
                cmd.spawn().expect("failed to launch mdview via open");
                return;
            }
        }
    }

    let mut cmd = Command::new(&exe);
    cmd.args(&child_args).stdout(Stdio::null()).stderr(Stdio::inherit());
    if stdin_read {
        cmd.stdin(Stdio::piped());
        let mut child = cmd.spawn().expect("failed to launch mdview");
        if let Some(mut child_stdin) = child.stdin.take() {
            use std::io::Write as _;
            child_stdin
                .write_all(args.body.as_deref().unwrap_or("").as_bytes())
                .ok();
        }
    } else {
        cmd.stdin(Stdio::null());
        cmd.spawn().expect("failed to launch mdview");
    }
}
