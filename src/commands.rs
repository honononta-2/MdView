/// ファイルパスを検証・正規化し、機密性の高いシステムディレクトリへのアクセスをブロックする
pub(crate) fn validate_path(path: &str) -> Result<std::path::PathBuf, String> {
    if path.contains('\0') {
        return Err("Invalid path".to_string());
    }
    let p = std::path::Path::new(path);

    // 正規パスに解決し、新規ファイルなら親ディレクトリを正規化する
    let canonical = dunce::canonicalize(p).or_else(|_| {
        p.parent()
            .ok_or_else(|| "Invalid path".to_string())
            .and_then(|parent| {
                dunce::canonicalize(parent).map_err(|e| format!("Invalid path: {}", e))
            })
            .map(|cp| cp.join(p.file_name().unwrap_or_default()))
    })?;

    let path_str = canonical.to_string_lossy();
    let mut blocked: Vec<String> = if cfg!(target_os = "windows") {
        let mut v = Vec::new();
        if let Ok(windir) = std::env::var("SystemRoot").or_else(|_| std::env::var("windir")) {
            v.push(windir);
        }
        if let Ok(pf) = std::env::var("ProgramFiles") {
            v.push(pf);
        }
        if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
            v.push(pf86);
        }
        v
    } else {
        vec![
            "/etc".to_string(),
            "/private/etc".to_string(),
            "/usr".to_string(),
            "/bin".to_string(),
            "/sbin".to_string(),
            "/System".to_string(),
        ]
    };
    if let Some(home) = dirs::home_dir() {
        let home_str = home.to_string_lossy();
        if cfg!(target_os = "windows") {
            blocked.push(format!("{}\\.ssh", home_str));
            blocked.push(format!("{}\\.aws", home_str));
        } else {
            blocked.push(format!("{}/.ssh", home_str));
            blocked.push(format!("{}/.aws", home_str));
            blocked.push(format!("{}/.gnupg", home_str));
        }
    }
    // Windowsは大文字小文字を区別しないため小文字化して比較する
    let case_insensitive = cfg!(target_os = "windows");
    let target = if case_insensitive {
        path_str.to_lowercase()
    } else {
        path_str.to_string()
    };
    for prefix in &blocked {
        let needle = if case_insensitive {
            prefix.to_lowercase()
        } else {
            prefix.clone()
        };
        if target.starts_with(&needle) {
            return Err(format!("Access denied: {}", prefix));
        }
    }
    Ok(canonical)
}

/// ドキュメントを読み込み、先頭のUTF-8 BOMを除去する
pub(crate) fn read_document<P: AsRef<std::path::Path>>(path: P) -> std::io::Result<String> {
    let mut s = std::fs::read_to_string(path)?;
    if s.starts_with('\u{feff}') {
        s.remove(0);
    }
    Ok(s)
}

/// 一時ファイルへ書いてからrenameするアトミック書き込み
pub(crate) fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or_else(|| "Invalid path".to_string())?;
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(".{}.{}.tmp", file_name, std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("Failed to write {}: {}", tmp.display(), e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Failed to write {}: {}", path.display(), e)
    })
}

/// パスを検証してからアトミックに保存する
pub(crate) fn save_file(path: &str, content: &str) -> Result<std::path::PathBuf, String> {
    let path = validate_path(path)?;
    atomic_write(&path, content.as_bytes())?;
    Ok(path)
}
