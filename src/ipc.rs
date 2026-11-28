use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::state::Bridge as AppHandle;

const MAX_IPC_SIZE: u64 = 50 * 1024 * 1024;

// --- プラットフォーム固有のトランスポート ---

#[cfg(unix)]
mod transport {
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;

    pub type Stream = UnixStream;
    pub const INSTANCE_EXT: &str = "sock";

    pub struct Listener(UnixListener);

    impl Listener {
        pub fn accept_next(&self) -> Option<Stream> {
            self.0.accept().ok().map(|(s, _)| s)
        }
    }

    pub fn instance_dir() -> PathBuf {
        let uid = unsafe { libc::getuid() };
        let dir = std::env::temp_dir().join(format!("mdview-{}", uid));
        if !dir.exists() {
            std::fs::create_dir_all(&dir).ok();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).ok();
        }
        dir
    }

    pub fn instance_file(id: &str) -> PathBuf {
        instance_dir().join(format!("{}.{}", id, INSTANCE_EXT))
    }

    pub fn connect(id: &str) -> std::io::Result<Stream> {
        let path = instance_file(id);
        let stream = UnixStream::connect(&path)?;
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(std::time::Duration::from_secs(5)))?;
        Ok(stream)
    }

    pub fn bind(id: &str) -> std::io::Result<Listener> {
        let path = instance_file(id);
        std::fs::remove_file(&path).ok();
        Ok(Listener(UnixListener::bind(&path)?))
    }
}

#[cfg(windows)]
mod transport {
    use std::ffi::c_void;
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};

    pub const INSTANCE_EXT: &str = "pipe";

    const INVALID_HANDLE_VALUE: isize = -1;
    const PIPE_ACCESS_DUPLEX: u32 = 0x00000003;
    const PIPE_TYPE_BYTE: u32 = 0x00000000;
    const PIPE_READMODE_BYTE: u32 = 0x00000000;
    const PIPE_WAIT: u32 = 0x00000000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x00000008;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const GENERIC_READ: u32 = 0x80000000;
    const GENERIC_WRITE: u32 = 0x40000000;
    const OPEN_EXISTING: u32 = 3;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER: u32 = 1;
    const SDDL_REVISION_1: u32 = 1;
    const ERROR_PIPE_BUSY: u32 = 231;
    const ERROR_PIPE_CONNECTED: u32 = 535;

    #[repr(C)]
    #[allow(non_snake_case)]
    struct SECURITY_ATTRIBUTES {
        nLength: u32,
        lpSecurityDescriptor: *mut c_void,
        bInheritHandle: i32,
    }

    #[repr(C)]
    #[allow(non_snake_case)]
    struct SID_AND_ATTRIBUTES {
        Sid: *mut c_void,
        Attributes: u32,
    }

    #[repr(C)]
    #[allow(non_snake_case)]
    struct TOKEN_USER_DATA {
        User: SID_AND_ATTRIBUTES,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn CloseHandle(handle: isize) -> i32;
        fn LocalFree(mem: *mut c_void) -> *mut c_void;
        fn GetLastError() -> u32;
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buf: u32,
            in_buf: u32,
            default_timeout: u32,
            sa: *mut SECURITY_ATTRIBUTES,
        ) -> isize;
        fn ConnectNamedPipe(pipe: isize, overlapped: *mut c_void) -> i32;
        fn DisconnectNamedPipe(pipe: isize) -> i32;
        fn FlushFileBuffers(file: isize) -> i32;
        fn WaitNamedPipeW(name: *const u16, timeout: u32) -> i32;
        fn CreateFileW(
            name: *const u16,
            desired_access: u32,
            share_mode: u32,
            sa: *mut SECURITY_ATTRIBUTES,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template: isize,
        ) -> isize;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(process: isize, desired_access: u32, token: *mut isize) -> i32;
        fn GetTokenInformation(
            token: isize,
            info_class: u32,
            info: *mut c_void,
            info_len: u32,
            return_len: *mut u32,
        ) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_sd: *const u16,
            revision: u32,
            sd: *mut *mut c_void,
            sd_size: *mut u32,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn current_user_sid() -> io::Result<&'static str> {
        static SID: OnceLock<Result<String, String>> = OnceLock::new();
        let res = SID.get_or_init(|| unsafe {
            let mut token: isize = 0;
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(format!("OpenProcessToken failed: {}", GetLastError()));
            }
            let mut needed: u32 = 0;
            GetTokenInformation(token, TOKEN_USER, std::ptr::null_mut(), 0, &mut needed);
            if needed == 0 {
                CloseHandle(token);
                return Err(format!("GetTokenInformation size failed: {}", GetLastError()));
            }
            let mut buf = vec![0u8; needed as usize];
            if GetTokenInformation(token, TOKEN_USER, buf.as_mut_ptr() as *mut c_void, needed, &mut needed) == 0 {
                let err = GetLastError();
                CloseHandle(token);
                return Err(format!("GetTokenInformation failed: {}", err));
            }
            CloseHandle(token);
            let tu = &*(buf.as_ptr() as *const TOKEN_USER_DATA);
            let mut str_sid: *mut u16 = std::ptr::null_mut();
            if ConvertSidToStringSidW(tu.User.Sid, &mut str_sid) == 0 || str_sid.is_null() {
                return Err(format!("ConvertSidToStringSidW failed: {}", GetLastError()));
            }
            let mut len = 0usize;
            while *str_sid.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(str_sid, len);
            let s = String::from_utf16_lossy(slice);
            LocalFree(str_sid as *mut c_void);
            Ok(s)
        });
        match res {
            Ok(s) => Ok(s.as_str()),
            Err(e) => Err(io::Error::new(io::ErrorKind::Other, e.clone())),
        }
    }

    fn pipe_name(id: &str) -> io::Result<Vec<u16>> {
        let sid = current_user_sid()?;
        Ok(wide(&format!(r"\\.\pipe\mdview-{}-{}", sid, id)))
    }

    fn create_pipe_instance(name_w: &[u16]) -> io::Result<isize> {
        let sid = current_user_sid()?;
        let sddl_w = wide(&format!("D:P(A;;GA;;;{})", sid));
        unsafe {
            let mut sd: *mut c_void = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_w.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            ) == 0
                || sd.is_null()
            {
                return Err(io::Error::last_os_error());
            }
            let mut sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let handle = CreateNamedPipeW(
                name_w.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                65536,
                65536,
                5000,
                &mut sa,
            );
            LocalFree(sd);
            if handle == INVALID_HANDLE_VALUE {
                Err(io::Error::last_os_error())
            } else {
                Ok(handle)
            }
        }
    }

    pub struct Stream {
        file: File,
        is_server: bool,
    }

    impl Read for Stream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.file.read(buf)
        }
    }

    impl Write for Stream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.file.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.file.flush()
        }
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            if self.is_server {
                let raw = self.file.as_raw_handle() as isize;
                unsafe {
                    FlushFileBuffers(raw);
                    DisconnectNamedPipe(raw);
                }
            }
        }
    }

    pub struct Listener {
        name_w: Vec<u16>,
        next_handle: Mutex<Option<isize>>,
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            if let Ok(mut guard) = self.next_handle.lock() {
                if let Some(h) = guard.take() {
                    unsafe {
                        CloseHandle(h);
                    }
                }
            }
        }
    }

    impl Listener {
        pub fn accept_next(&self) -> Option<Stream> {
            let handle = {
                let mut guard = self.next_handle.lock().ok()?;
                match guard.take() {
                    Some(h) => h,
                    None => create_pipe_instance(&self.name_w).ok()?,
                }
            };
            let connected = unsafe {
                let ok = ConnectNamedPipe(handle, std::ptr::null_mut());
                ok != 0 || GetLastError() == ERROR_PIPE_CONNECTED
            };
            if !connected {
                unsafe {
                    CloseHandle(handle);
                }
                return None;
            }
            if let Ok(next) = create_pipe_instance(&self.name_w) {
                if let Ok(mut guard) = self.next_handle.lock() {
                    *guard = Some(next);
                } else {
                    unsafe {
                        CloseHandle(next);
                    }
                }
            }
            let file = unsafe { File::from_raw_handle(handle as RawHandle) };
            Some(Stream { file, is_server: true })
        }
    }

    pub fn instance_dir() -> PathBuf {
        let username = std::env::var("USERNAME").unwrap_or_else(|_| "default".into());
        let dir = std::env::temp_dir().join(format!("mdview-{}", username));
        if !dir.exists() {
            std::fs::create_dir_all(&dir).ok();
        }
        dir
    }

    pub fn instance_file(id: &str) -> PathBuf {
        instance_dir().join(format!("{}.{}", id, INSTANCE_EXT))
    }

    pub fn connect(id: &str) -> io::Result<Stream> {
        let name_w = pipe_name(id)?;
        for _ in 0..3 {
            let handle = unsafe {
                CreateFileW(
                    name_w.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null_mut(),
                    OPEN_EXISTING,
                    0,
                    0,
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                let file = unsafe { File::from_raw_handle(handle as RawHandle) };
                return Ok(Stream { file, is_server: false });
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_BUSY {
                unsafe {
                    WaitNamedPipeW(name_w.as_ptr(), 5000);
                }
                continue;
            }
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, "Timed out connecting to named pipe"))
    }

    pub fn bind(id: &str) -> io::Result<Listener> {
        let name_w = pipe_name(id)?;
        let handle = create_pipe_instance(&name_w)?;
        let marker = instance_file(id);
        std::fs::write(&marker, b"").ok();
        Ok(Listener {
            name_w,
            next_handle: Mutex::new(Some(handle)),
        })
    }
}

// --- 公開API ---

pub fn instance_file(id: &str) -> PathBuf {
    transport::instance_file(id)
}

fn read_line_limited(stream: &mut impl Read) -> std::io::Result<String> {
    let mut reader = BufReader::new(stream.take(MAX_IPC_SIZE));
    let mut line = String::new();
    reader.read_line(&mut line)?;
    Ok(line)
}

fn send_request(stream: &mut (impl Read + Write), json: &str) -> std::io::Result<String> {
    stream.write_all(json.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    read_line_limited(stream)
}

#[derive(Deserialize)]
#[serde(tag = "type")]
pub(crate) enum IpcRequest {
    Update { body: Option<String>, title: Option<String> },
    Query { properties: Vec<String> },
    Grep { pattern: String },
    Lines { start: usize, end: usize },
    Delete { ranges: Vec<(usize, usize)> },
    Insert { line: usize, content: String },
    Replace { start: usize, end: usize, content: String },
    CreateWindow {
        #[serde(default)]
        id: Option<String>,
        file: Option<String>,
        body: Option<String>,
        title: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
pub(crate) struct IpcResponse {
    pub(crate) ok: bool,
    pub(crate) value: Option<String>,
}

/// "199-200" → (199, 200), "42" → (42, 42)
fn parse_single_range(s: &str) -> Result<(usize, usize), String> {
    if let Some((a, b)) = s.split_once('-') {
        let start = a.trim().parse::<usize>().map_err(|_| format!("Invalid range: {}", s))?;
        let end = b.trim().parse::<usize>().map_err(|_| format!("Invalid range: {}", s))?;
        Ok((start, end))
    } else {
        let n = s.trim().parse::<usize>().map_err(|_| format!("Invalid line number: {}", s))?;
        Ok((n, n))
    }
}

/// "199-200,203,210-215" → [(199,200),(203,203),(210,215)]
fn parse_ranges(s: &str) -> Result<Vec<(usize, usize)>, String> {
    s.split(',').map(|part| parse_single_range(part.trim())).collect()
}

pub fn send_to_existing(id: &str, args: &crate::cli::CliArgs) -> Result<(), Box<dyn std::error::Error>> {
    let mut stream = transport::connect(id)?;

    let request = if !args.query.is_empty() {
        let props: Vec<String> = args.query.iter().map(|q| format!("{:?}", q).to_lowercase()).collect();
        serde_json::json!({ "type": "Query", "properties": props })
    } else if let Some(ref pattern) = args.grep {
        serde_json::json!({ "type": "Grep", "pattern": pattern })
    } else if let Some(ref range) = args.lines {
        let (start, end) = parse_single_range(range)?;
        serde_json::json!({ "type": "Lines", "start": start, "end": end })
    } else if let Some(ref ranges) = args.delete {
        let parsed = parse_ranges(ranges)?;
        serde_json::json!({ "type": "Delete", "ranges": parsed })
    } else if let Some(line) = args.insert {
        let content = args.content.as_ref().ok_or("mdview: --content is required with --insert")?;
        serde_json::json!({ "type": "Insert", "line": line, "content": content })
    } else if let Some(ref range) = args.replace {
        let (start, end) = parse_single_range(range)?;
        let content = args.content.as_ref().ok_or("mdview: --content is required with --replace")?;
        serde_json::json!({ "type": "Replace", "start": start, "end": end, "content": content })
    } else {
        serde_json::json!({ "type": "Update", "body": args.body, "title": args.title })
    };

    let response_buf = send_request(&mut stream, &request.to_string())?;
    let resp = serde_json::from_str::<IpcResponse>(response_buf.trim())?;

    // 読み取り操作: 結果を標準出力に出力
    if !args.query.is_empty() || args.grep.is_some() || args.lines.is_some() {
        if resp.ok {
            if let Some(value) = resp.value {
                println!("{}", value);
            }
            std::process::exit(0);
        } else {
            if let Some(value) = resp.value {
                eprintln!("mdview: {}", value);
            }
            std::process::exit(1);
        }
    }

    // 書き込み操作: 終了コードのみ
    if !resp.ok {
        if let Some(value) = resp.value {
            eprintln!("mdview: {}", value);
        }
        std::process::exit(1);
    }

    Ok(())
}

/// プライマリプロセスにCreateWindowリクエストを送信する。
/// プライマリが処理した場合はOk(())を返し、プライマリが存在しない場合はErrを返す。
pub fn send_create_window(
    id: Option<String>,
    file: Option<String>,
    body: Option<String>,
    title: Option<String>,
    id_already_printed: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut stream = transport::connect("mdview-primary")?;

    let request = serde_json::json!({
        "type": "CreateWindow",
        "id": id,
        "file": file,
        "body": body,
        "title": title,
    });

    let response_buf = send_request(&mut stream, &request.to_string())?;
    let resp = serde_json::from_str::<IpcResponse>(response_buf.trim())?;
    if resp.ok {
        if let Some(instance_id) = resp.value {
            if !id_already_printed {
                println!("{}", instance_id);
            }
        }
    } else {
        if let Some(value) = resp.value {
            eprintln!("mdview: {}", value);
        }
        std::process::exit(1);
    }

    Ok(())
}

/// ウィンドウごとのIPCリスナー
pub fn start_listener(instance_id: String, window_label: String, app: AppHandle) {
    std::thread::spawn(move || {
        let listener = match transport::bind(&instance_id) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("mdview: Failed to start IPC listener for {}: {}", instance_id, e);
                return;
            }
        };

        while let Some(mut stream) = listener.accept_next() {
            handle_stream(&app, &window_label, &mut stream);
        }
    });
}

/// プライマリソケットリスナー — CreateWindowリクエストのみを処理
pub fn start_primary_listener(app: AppHandle) {
    std::thread::spawn(move || {
        let listener = match transport::bind("mdview-primary") {
            Ok(l) => l,
            Err(e) => {
                eprintln!("mdview: Failed to start primary listener: {}", e);
                return;
            }
        };

        while let Some(mut stream) = listener.accept_next() {
            handle_primary_stream(&app, &mut stream);
        }
    });
}

fn handle_stream(app: &AppHandle, window_label: &str, stream: &mut (impl Read + Write)) {
    let Ok(buf) = read_line_limited(stream) else {
        return;
    };
    if let Ok(req) = serde_json::from_str::<IpcRequest>(buf.trim()) {
        let response = match req {
            IpcRequest::Update { body, title } => handle_update(app, window_label, body, title),
            IpcRequest::Query { properties } => handle_query(app, window_label, &properties),
            IpcRequest::Grep { pattern } => handle_grep(app, window_label, &pattern),
            IpcRequest::Lines { start, end } => handle_lines(app, window_label, start, end),
            IpcRequest::Delete { ranges } => handle_delete(app, window_label, ranges),
            IpcRequest::Insert { line, content } => handle_insert(app, window_label, line, &content),
            IpcRequest::Replace { start, end, content } => handle_replace(app, window_label, start, end, &content),
            IpcRequest::CreateWindow { id, file, body, title } => {
                match app.create_window(id, file, body, title) {
                    Ok(id) => IpcResponse { ok: true, value: Some(id) },
                    Err(e) => IpcResponse { ok: false, value: Some(e) },
                }
            }
        };

        let resp_json = serde_json::to_string(&response).unwrap_or_default();
        let _ = stream.write_all(resp_json.as_bytes());
        let _ = stream.write_all(b"\n");
        let _ = stream.flush();
    }
}

fn handle_primary_stream(app: &AppHandle, stream: &mut (impl Read + Write)) {
    let Ok(buf) = read_line_limited(stream) else {
        return;
    };
    if let Ok(req) = serde_json::from_str::<IpcRequest>(buf.trim()) {
        let response = match req {
            IpcRequest::CreateWindow { id, file, body, title } => {
                match app.create_window(id, file, body, title) {
                    Ok(id) => IpcResponse { ok: true, value: Some(id) },
                    Err(e) => IpcResponse { ok: false, value: Some(e) },
                }
            }
            _ => IpcResponse { ok: false, value: Some("Primary socket only accepts CreateWindow".to_string()) },
        };

        let resp_json = serde_json::to_string(&response).unwrap_or_default();
        let _ = stream.write_all(resp_json.as_bytes());
        let _ = stream.write_all(b"\n");
        let _ = stream.flush();
    }
}

pub fn list_instances() {
    let dir = transport::instance_dir();
    if !dir.exists() {
        std::process::exit(1);
    }

    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => {
            std::process::exit(1);
        }
    };

    let mut found = false;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().map(|e| e == transport::INSTANCE_EXT).unwrap_or(false) {
            if let Some(id) = path.file_stem().and_then(|s| s.to_str()) {
                // プライマリソケットはスキップ
                if id == "mdview-primary" {
                    continue;
                }
                if let Ok(mut stream) = transport::connect(id) {
                    let req = r#"{"type":"Query","properties":["title"]}"#;
                    if let Ok(buf) = send_request(&mut stream, req) {
                        if let Ok(resp) = serde_json::from_str::<serde_json::Value>(buf.trim()) {
                            let title = resp
                                .get("value")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Untitled");
                            println!("{}\t{}", id, title);
                            found = true;
                            continue;
                        }
                    }
                }
                // 古いエントリ — スキップ
            }
        }
    }

    if !found {
        std::process::exit(1);
    }
}

// --- ハンドラ関数 ---

pub(crate) fn handle_update(app: &AppHandle, window_label: &str, body: Option<String>, title: Option<String>) -> IpcResponse {
    let _ = app.emit_to(window_label, "content-update", serde_json::json!({ "body": body, "title": title }));
    {
        let states = &app.states;
        let mut states = states.lock().unwrap();
        if let Some(state) = states.get_mut(window_label) {
            if let Some(ref b) = body {
                state.current_content = b.clone();
                state.dirty = true;
            }
            if let Some(ref t) = title {
                state.title = t.clone();
            }
        }
    }
    IpcResponse { ok: true, value: None }
}

fn query_single(state: &crate::state::WindowState, property: &str) -> Option<serde_json::Value> {
    match property {
        "path" => {
            if !state.path_disclosure {
                return None;
            }
            state.saved_path.as_ref().map(|p| serde_json::Value::String(p.clone()))
        }
        "body" => Some(serde_json::Value::String(state.current_content.clone())),
        "title" => Some(serde_json::Value::String(state.title.clone())),
        "status" => {
            Some(serde_json::json!({
                "path": if state.path_disclosure { state.saved_path.clone() } else { None::<String> },
                "title": state.title,
                "saved": state.saved_path.is_some(),
                "dirty": state.dirty,
                "path_disclosure": state.path_disclosure,
            }))
        }
        "linecount" => {
            let count = state.current_content.split('\n').count();
            let count = if state.current_content.ends_with('\n') { count - 1 } else { count };
            Some(serde_json::json!(count))
        }
        _ => None,
    }
}

const ALL_PROPERTIES: &[&str] = &["path", "body", "title", "linecount"];

pub(crate) fn handle_query(app: &AppHandle, window_label: &str, properties: &[String]) -> IpcResponse {
    let states = &app.states;
    let states = states.lock().unwrap();

    let state = match states.get(window_label) {
        Some(s) => s,
        None => return IpcResponse { ok: false, value: Some(format!("Window not found: {}", window_label)) },
    };

    // "all"を全プロパティに展開
    let expanded: Vec<&str> = if properties.iter().any(|p| p == "all") {
        ALL_PROPERTIES.to_vec()
    } else {
        properties.iter().map(|s| s.as_str()).collect()
    };

    // 単一プロパティ: 後方互換性のためプレーン値を返す
    if expanded.len() == 1 {
        let prop = expanded[0];
        if prop == "status" {
            if let Some(val) = query_single(state, prop) {
                return IpcResponse { ok: true, value: Some(val.to_string()) };
            }
            return IpcResponse { ok: false, value: None };
        }
        return match query_single(state, prop) {
            Some(serde_json::Value::String(s)) => IpcResponse { ok: true, value: Some(s) },
            Some(val) => IpcResponse { ok: true, value: Some(val.to_string()) },
            None => IpcResponse { ok: false, value: None },
        };
    }

    // 複数プロパティ: JSONオブジェクトを返す
    let mut map = serde_json::Map::new();
    for prop in &expanded {
        if let Some(val) = query_single(state, prop) {
            map.insert(prop.to_string(), val);
        } else {
            map.insert(prop.to_string(), serde_json::Value::Null);
        }
    }
    IpcResponse { ok: true, value: Some(serde_json::Value::Object(map).to_string()) }
}

pub(crate) fn handle_grep(app: &AppHandle, window_label: &str, pattern: &str) -> IpcResponse {
    let states = &app.states;
    let states = states.lock().unwrap();

    let state = match states.get(window_label) {
        Some(s) => s,
        None => return IpcResponse { ok: false, value: Some(format!("Window not found: {}", window_label)) },
    };

    let regex = match regex::Regex::new(pattern) {
        Ok(r) => r,
        Err(e) => return IpcResponse { ok: false, value: Some(format!("Invalid regex: {}", e)) },
    };

    let mut results = Vec::new();
    for (i, line) in state.current_content.split('\n').enumerate() {
        if regex.is_match(line) {
            results.push(format!("{}:{}", i + 1, line));
        }
    }

    if results.is_empty() {
        IpcResponse { ok: false, value: None }
    } else {
        IpcResponse { ok: true, value: Some(results.join("\n")) }
    }
}

pub(crate) fn handle_lines(app: &AppHandle, window_label: &str, start: usize, end: usize) -> IpcResponse {
    let states = &app.states;
    let states = states.lock().unwrap();

    let state = match states.get(window_label) {
        Some(s) => s,
        None => return IpcResponse { ok: false, value: Some(format!("Window not found: {}", window_label)) },
    };

    let lines: Vec<&str> = state.current_content.split('\n').collect();
    let total = lines.len();

    if start < 1 || start > total || end < start || end > total {
        return IpcResponse {
            ok: false,
            value: Some(format!("Line range {}-{} out of bounds (1-{})", start, end, total)),
        };
    }

    let mut results = Vec::new();
    for i in (start - 1)..end {
        results.push(format!("{}:{}", i + 1, lines[i]));
    }

    IpcResponse { ok: true, value: Some(results.join("\n")) }
}

/// current_contentに編集を適用し、フロントエンドに通知する
fn apply_edit(app: &AppHandle, window_label: &str, editor: impl FnOnce(&mut Vec<String>) -> Result<(), String>) -> IpcResponse {
    let states = &app.states;
    let mut states = states.lock().unwrap();

    let state = match states.get_mut(window_label) {
        Some(s) => s,
        None => return IpcResponse { ok: false, value: Some(format!("Window not found: {}", window_label)) },
    };

    let mut lines: Vec<String> = state.current_content.split('\n').map(String::from).collect();

    if let Err(e) = editor(&mut lines) {
        return IpcResponse { ok: false, value: Some(e) };
    }

    let new_content = lines.join("\n");
    state.current_content = new_content.clone();
    state.dirty = true;

    let _ = app.emit_to(window_label, "content-update", serde_json::json!({ "body": new_content }));

    IpcResponse { ok: true, value: None }
}

pub(crate) fn handle_delete(app: &AppHandle, window_label: &str, mut ranges: Vec<(usize, usize)>) -> IpcResponse {
    ranges.sort_by(|a, b| b.0.cmp(&a.0));

    apply_edit(app, window_label, |lines| {
        for (start, end) in &ranges {
            if *start < 1 || *end > lines.len() || *start > *end {
                return Err(format!("Range {}-{} out of bounds (1-{})", start, end, lines.len()));
            }
            lines.drain((start - 1)..*end);
        }
        Ok(())
    })
}

pub(crate) fn handle_insert(app: &AppHandle, window_label: &str, line: usize, content: &str) -> IpcResponse {
    let new_lines: Vec<String> = content.split('\n').map(String::from).collect();

    apply_edit(app, window_label, |lines| {
        if line < 1 || line > lines.len() + 1 {
            return Err(format!("Line {} out of bounds (1-{})", line, lines.len() + 1));
        }
        let insert_pos = line - 1;
        for (i, new_line) in new_lines.iter().enumerate() {
            lines.insert(insert_pos + i, new_line.clone());
        }
        Ok(())
    })
}

pub(crate) fn handle_replace(app: &AppHandle, window_label: &str, start: usize, end: usize, content: &str) -> IpcResponse {
    let new_lines: Vec<String> = if content.is_empty() {
        Vec::new()
    } else {
        content.split('\n').map(String::from).collect()
    };

    apply_edit(app, window_label, |lines| {
        if start < 1 || end > lines.len() || start > end {
            return Err(format!("Range {}-{} out of bounds (1-{})", start, end, lines.len()));
        }
        lines.drain((start - 1)..end);
        for (i, new_line) in new_lines.iter().enumerate() {
            lines.insert(start - 1 + i, new_line.clone());
        }
        Ok(())
    })
}
