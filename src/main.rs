#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{CursorIcon, Icon, ResizeDirection, Window, WindowBuilder};
use wry::{http::Request, WebViewBuilder};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const APP_W: f64 = 1536.0;
const APP_H: f64 = 1024.0;
const MIN_W: f64 = 1180.0;
const MIN_H: f64 = 760.0;
const TIMER_MS: u64 = 1000;
const MODEL_SCAN_INTERVAL_SECS: u64 = 60;
const MODEL_SCAN_LIMIT: usize = 500;

const HTML_TEMPLATE: &str = include_str!("ui.html");

type HWND = isize;
type HINSTANCE = isize;

#[repr(C)]
struct OPENFILENAMEW {
    l_struct_size: u32,
    hwnd_owner: HWND,
    h_instance: HINSTANCE,
    lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16,
    n_max_cust_filter: u32,
    n_filter_index: u32,
    lpstr_file: *mut u16,
    n_max_file: u32,
    lpstr_file_title: *mut u16,
    n_max_file_title: u32,
    lpstr_initial_dir: *const u16,
    lpstr_title: *const u16,
    flags: u32,
    n_file_offset: u16,
    n_file_extension: u16,
    lpstr_def_ext: *const u16,
    l_cust_data: isize,
    lpfn_hook: *mut c_void,
    lp_template_name: *const u16,
    pv_reserved: *mut c_void,
    dw_reserved: u32,
    flags_ex: u32,
}

#[link(name = "comdlg32")]
extern "system" {
    fn GetOpenFileNameW(lpofn: *mut OPENFILENAMEW) -> i32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn MultiByteToWideChar(
        code_page: u32,
        flags: u32,
        multi_byte: *const i8,
        multi_byte_len: i32,
        wide_char: *mut u16,
        wide_char_len: i32,
    ) -> i32;
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Config {
    llama: String,
    mode: String,
    host: String,
    port: String,
    model_dir: String,
    model_file: String,
    mmproj: String,
    router: String,
    ctx: String,
    max_models: String,
    idle: String,
    mtp: String,
    top_p: String,
    top_k: String,
    min_p: String,
    parallel: String,
    temperature: String,
    presence: String,
    repeat: String,
    flash: bool,
    context_shift: bool,
    extra: String,
    route_model: String,
}

impl Config {
    fn defaults(root: &Path) -> Self {
        let router = root.join("llamaStudio").join("router_models.ini");
        let router_config = RouterConfig::read(&router);
        let first = router_config.first_model();
        let model_file = first
            .as_ref()
            .and_then(|m| m.values.get("model").cloned())
            .unwrap_or_else(|| find_first_gguf(&root.join("models")).unwrap_or_default());
        let model_dir = Path::new(&model_file)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| root.join("models").to_string_lossy().to_string());
        let llama = "llama-server".to_string();

        Self {
            llama,
            mode: "路由模式".to_string(),
            host: "127.0.0.1".to_string(),
            port: "8091".to_string(),
            model_dir,
            model_file,
            mmproj: first
                .as_ref()
                .and_then(|m| m.values.get("mmproj").cloned())
                .unwrap_or_default(),
            router: router.to_string_lossy().to_string(),
            ctx: value_or(first.as_ref(), "ctx-size", "65536"),
            max_models: "1".to_string(),
            idle: "300".to_string(),
            mtp: value_or(first.as_ref(), "spec-draft-n-max", "0"),
            top_p: value_or(first.as_ref(), "top-p", "0.95"),
            top_k: value_or(first.as_ref(), "top-k", "20"),
            min_p: value_or(first.as_ref(), "min-p", "0"),
            parallel: "1".to_string(),
            temperature: value_or(first.as_ref(), "temperature", "0.6"),
            presence: value_or(first.as_ref(), "presence-penalty", "0.0"),
            repeat: value_or(first.as_ref(), "repeat-penalty", "1.0"),
            flash: router_config.flash,
            context_shift: true,
            extra: first
                .as_ref()
                .and_then(|m| m.values.get("tensor-split").map(|v| format!("-ts {}", v)))
                .unwrap_or_else(|| "-ts 20,80".to_string()),
            route_model: first
                .map(|m| m.name)
                .unwrap_or_else(|| "server 未运行".to_string()),
        }
    }

    fn load(root: &Path) -> Self {
        let mut cfg = Self::defaults(root);
        let path = root.join("llamaStudio").join("config.ini");
        let values = fs::read_to_string(path)
            .map(|s| parse_ini(&s))
            .unwrap_or_default();
        cfg.llama = take_any(&values, &["llama", "llama_server"], &cfg.llama);
        cfg.mode = take(&values, "mode", &cfg.mode);
        cfg.host = take(&values, "host", &cfg.host);
        cfg.port = take(&values, "port", &cfg.port);
        cfg.model_dir = take_any(&values, &["model_dir", "models_dir"], &cfg.model_dir);
        cfg.model_file = take(&values, "model_file", &cfg.model_file);
        cfg.mmproj = take(&values, "mmproj", &cfg.mmproj);
        cfg.router = take_any(&values, &["router", "router_config"], &cfg.router);
        cfg.ctx = take_any(&values, &["ctx", "ctx_size"], &cfg.ctx);
        cfg.max_models = take(&values, "max_models", &cfg.max_models);
        cfg.idle = take_any(&values, &["idle", "idle_seconds"], &cfg.idle);
        cfg.mtp = take(&values, "mtp", &cfg.mtp);
        cfg.top_p = take(&values, "top_p", &cfg.top_p);
        cfg.top_k = take(&values, "top_k", &cfg.top_k);
        cfg.min_p = take(&values, "min_p", &cfg.min_p);
        cfg.parallel = take(&values, "parallel", &cfg.parallel);
        cfg.temperature = take(&values, "temperature", &cfg.temperature);
        cfg.presence = take_any(&values, &["presence", "presence_penalty"], &cfg.presence);
        cfg.repeat = take_any(&values, &["repeat", "repeat_penalty"], &cfg.repeat);
        cfg.extra = take_any(&values, &["extra", "extra_args"], &cfg.extra);
        cfg.route_model = take(&values, "route_model", &cfg.route_model);
        cfg.flash = values
            .get("flash")
            .or_else(|| values.get("flash_attn"))
            .map(|v| is_on(v))
            .unwrap_or(cfg.flash);
        cfg.context_shift = values
            .get("context_shift")
            .map(|v| is_on(v))
            .unwrap_or(cfg.context_shift);
        cfg
    }

    fn save(&self, root: &Path) -> Result<(), String> {
        let dir = root.join("llamaStudio");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let text = format!(
            concat!(
                "llama = {}\nmode = {}\nhost = {}\nport = {}\nmodel_dir = {}\n",
                "model_file = {}\nmmproj = {}\nrouter = {}\nctx = {}\nmax_models = {}\n",
                "idle = {}\nmtp = {}\ntop_p = {}\ntop_k = {}\nmin_p = {}\nparallel = {}\n",
                "temperature = {}\npresence = {}\nrepeat = {}\nflash = {}\n",
                "context_shift = {}\nextra = {}\nroute_model = {}\n"
            ),
            self.llama,
            self.mode,
            self.host,
            self.port,
            self.model_dir,
            self.model_file,
            self.mmproj,
            self.router,
            self.ctx,
            self.max_models,
            self.idle,
            self.mtp,
            self.top_p,
            self.top_k,
            self.min_p,
            self.parallel,
            self.temperature,
            self.presence,
            self.repeat,
            if self.flash { "on" } else { "off" },
            if self.context_shift { "on" } else { "off" },
            self.extra,
            self.route_model
        );
        fs::write(dir.join("config.ini"), text).map_err(|e| e.to_string())
    }
}

#[derive(Serialize)]
struct Snapshot {
    #[serde(flatten)]
    cfg: Config,
    status: String,
    running: bool,
    pid: Option<u32>,
    version: String,
    log_text: String,
    model_name: String,
    uptime: String,
    vram: String,
    models: Vec<ModelInfo>,
    model_count: usize,
    mmproj_count: usize,
    model_scan_message: String,
}

#[derive(Clone)]
struct ScannedModel {
    name: String,
    path: String,
    folder: String,
    size_bytes: u64,
    modified_ts: u64,
    quant: String,
}

#[derive(Serialize)]
struct ModelInfo {
    name: String,
    path: String,
    folder: String,
    size_bytes: u64,
    modified_ts: u64,
    quant: String,
    current: bool,
}

struct ModelScan {
    models: Vec<ScannedModel>,
    mmproj_count: usize,
    message: String,
}

struct AppState {
    root: PathBuf,
    cfg: Config,
    child: Option<Child>,
    pid: Option<u32>,
    status: String,
    version: String,
    log_path: PathBuf,
    log_text: String,
    started_at: Option<Instant>,
    vram: String,
    last_vram_check: Instant,
    models: Vec<ScannedModel>,
    mmproj_count: usize,
    model_scan_message: String,
    last_model_scan: Instant,
}

impl AppState {
    fn new(root: PathBuf) -> Self {
        let cfg = Config::load(&root);
        let vram = detect_vram().unwrap_or_else(|| "-".to_string());
        let model_scan = scan_model_dir(&cfg.model_dir);
        Self {
            root,
            cfg,
            child: None,
            pid: None,
            status: "未运行".to_string(),
            version: "9544".to_string(),
            log_path: PathBuf::new(),
            log_text: String::new(),
            started_at: None,
            vram,
            last_vram_check: Instant::now(),
            models: model_scan.models,
            mmproj_count: model_scan.mmproj_count,
            model_scan_message: model_scan.message,
            last_model_scan: Instant::now(),
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            cfg: self.cfg.clone(),
            status: self.status.clone(),
            running: self.is_running_like(),
            pid: self.pid,
            version: self.version.clone(),
            log_text: self.log_text.clone(),
            model_name: short_model_name(&self.cfg.route_model, &self.cfg.model_file),
            uptime: self.uptime(),
            vram: self.vram.clone(),
            models: self.model_snapshots(),
            model_count: self.models.len(),
            mmproj_count: self.mmproj_count,
            model_scan_message: self.model_scan_message.clone(),
        }
    }

    fn handle_ipc(&mut self, message: IpcMessage) {
        match message.cmd.as_str() {
            "set" => {
                if let (Some(key), Some(value)) = (message.key, message.value) {
                    let should_rescan = key == "model_dir";
                    self.set_value(&key, value);
                    self.save_config_quietly();
                    if should_rescan {
                        self.refresh_models();
                    }
                }
            }
            "start" => self.start(),
            "stop" => self.stop(),
            "killAll" => self.kill_all_servers(),
            "copyApi" => self.copy_api(),
            "clearLog" => self.log_text.clear(),
            "refreshModels" => {
                self.refresh_models();
                self.log("已刷新模型列表");
            }
            "useModel" => {
                if let Some(path) = message.value.and_then(|v| v.as_str().map(ToOwned::to_owned)) {
                    self.use_model(path);
                }
            }
            "saveConfig" => match self.cfg.save(&self.root) {
                Ok(()) => self.log("配置已保存"),
                Err(e) => self.log(&format!("保存配置失败: {e}")),
            },
            "openDownload" => {
                self.open_url("https://github.com/ggml-org/llama.cpp/releases");
            }
            "toggleMode" => {
                self.cfg.mode = if self.cfg.mode.contains("路由") {
                    "单模型模式".to_string()
                } else {
                    "路由模式".to_string()
                };
                self.save_config_quietly();
            }
            "pickLlama" => self.pick_file(
                "llama",
                "选择 llama-server.exe",
                "EXE\0*.exe\0所有文件\0*.*\0\0",
            ),
            "pickModelDir" => {
                self.pick_file("model_dir", "选择目录中的任意文件", "所有文件\0*.*\0\0")
            }
            "pickModel" => self.pick_file(
                "model_file",
                "选择 GGUF 模型",
                "GGUF\0*.gguf\0所有文件\0*.*\0\0",
            ),
            "pickMmproj" => {
                self.pick_file("mmproj", "选择 mmproj", "GGUF\0*.gguf\0所有文件\0*.*\0\0")
            }
            "clearMmproj" => {
                self.cfg.mmproj.clear();
                self.save_config_quietly();
            }
            "pickRouter" => self.pick_file(
                "router",
                "选择 router_models.ini",
                "INI\0*.ini\0所有文件\0*.*\0\0",
            ),
            "openRouter" => {
                let _ = Command::new("notepad.exe").arg(&self.cfg.router).spawn();
            }
            "reset" => {
                let defaults = Config::defaults(&self.root);
                self.cfg.ctx = defaults.ctx;
                self.cfg.max_models = defaults.max_models;
                self.cfg.idle = defaults.idle;
                self.cfg.mtp = defaults.mtp;
                self.cfg.top_p = defaults.top_p;
                self.cfg.top_k = defaults.top_k;
                self.cfg.min_p = defaults.min_p;
                self.cfg.parallel = defaults.parallel;
                self.cfg.temperature = defaults.temperature;
                self.cfg.presence = defaults.presence;
                self.cfg.repeat = defaults.repeat;
                self.save_config_quietly();
            }
            _ => {}
        }
    }

    fn set_value(&mut self, key: &str, value: serde_json::Value) {
        let text = value
            .as_str()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| value.to_string());
        match key {
            "llama" => self.cfg.llama = text,
            "mode" => self.cfg.mode = text,
            "host" => self.cfg.host = text,
            "port" => self.cfg.port = text,
            "model_dir" => self.cfg.model_dir = text,
            "model_file" => self.cfg.model_file = text,
            "mmproj" => self.cfg.mmproj = text,
            "router" => self.cfg.router = text,
            "ctx" => self.cfg.ctx = text,
            "max_models" => self.cfg.max_models = text,
            "idle" => self.cfg.idle = text,
            "mtp" => self.cfg.mtp = text,
            "top_p" => self.cfg.top_p = text,
            "top_k" => self.cfg.top_k = text,
            "min_p" => self.cfg.min_p = text,
            "parallel" => self.cfg.parallel = text,
            "temperature" => self.cfg.temperature = text,
            "presence" => self.cfg.presence = text,
            "repeat" => self.cfg.repeat = text,
            "extra" => self.cfg.extra = text,
            "flash" => self.cfg.flash = value.as_bool().unwrap_or(self.cfg.flash),
            "context_shift" => {
                self.cfg.context_shift = value.as_bool().unwrap_or(self.cfg.context_shift)
            }
            _ => {}
        }
    }

    fn model_snapshots(&self) -> Vec<ModelInfo> {
        self.models
            .iter()
            .map(|model| ModelInfo {
                name: model.name.clone(),
                path: model.path.clone(),
                folder: model.folder.clone(),
                size_bytes: model.size_bytes,
                modified_ts: model.modified_ts,
                quant: model.quant.clone(),
                current: same_path(&model.path, &self.cfg.model_file),
            })
            .collect()
    }

    fn refresh_models(&mut self) {
        let scan = scan_model_dir(&self.cfg.model_dir);
        self.models = scan.models;
        self.mmproj_count = scan.mmproj_count;
        self.model_scan_message = scan.message;
        self.last_model_scan = Instant::now();
    }

    fn use_model(&mut self, path: String) {
        let model_path = Path::new(&path);
        if !model_path.exists() || !is_gguf(model_path) || is_mmproj_file(model_path) {
            self.log("选择的文件不是可用的 GGUF 模型");
            return;
        }
        self.cfg.model_file = path.clone();
        self.cfg.route_model = model_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "未选择模型".to_string());
        self.save_config_quietly();
        self.refresh_models();
        self.log(&format!("已切换模型: {}", self.cfg.route_model));
    }

    fn pick_file(&mut self, key: &str, title: &str, filter: &str) {
        if let Some(path) = open_file_dialog(title, filter, self.current_value(key)) {
            if key == "model_dir" {
                if let Some(parent) = Path::new(&path).parent() {
                    self.set_value(
                        key,
                        serde_json::Value::String(parent.to_string_lossy().to_string()),
                    );
                    self.save_config_quietly();
                    self.refresh_models();
                }
            } else {
                self.set_value(key, serde_json::Value::String(path.clone()));
                if key == "model_file" {
                    if let Some(parent) = Path::new(&path).parent() {
                        self.cfg.model_dir = parent.to_string_lossy().to_string();
                    }
                    self.refresh_models();
                }
                self.save_config_quietly();
            }
        }
    }

    fn current_value(&self, key: &str) -> &str {
        match key {
            "llama" => &self.cfg.llama,
            "model_dir" => &self.cfg.model_dir,
            "model_file" => &self.cfg.model_file,
            "mmproj" => &self.cfg.mmproj,
            "router" => &self.cfg.router,
            _ => "",
        }
    }

    fn start(&mut self) {
        if let Err(e) = self.cfg.save(&self.root) {
            self.log(&format!("保存配置失败: {e}"));
        }
        if self.child.is_some() {
            self.log("已经有本窗口启动的服务在运行");
            return;
        }
        if self.port_online() {
            self.status = "端口被占用".to_string();
            self.log("端口已经在线或被占用，请先停止旧服务或换端口");
            return;
        }
        let server = resolve_server(&self.cfg.llama);
        if server != "llama-server" && !Path::new(&server).exists() {
            self.log(&format!("找不到 llama-server: {server}"));
            return;
        }
        let args = self.build_args();
        let log_dir = self.root.join("llamaStudio").join("logs");
        if let Err(e) = fs::create_dir_all(&log_dir) {
            self.log(&format!("创建日志目录失败: {e}"));
            return;
        }
        self.log_path = log_dir.join(format!("llama-{}.log", unix_stamp()));
        let out = match OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
        {
            Ok(f) => f,
            Err(e) => {
                self.log(&format!("创建日志失败: {e}"));
                return;
            }
        };
        let err = match out.try_clone() {
            Ok(f) => f,
            Err(e) => {
                self.log(&format!("日志重定向失败: {e}"));
                return;
            }
        };
        let mut cmd = Command::new(&server);
        cmd.args(&args)
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .current_dir(&self.root);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        self.append_log_header(&server, &args);
        match cmd.spawn() {
            Ok(child) => {
                self.pid = Some(child.id());
                self.child = Some(child);
                self.started_at = Some(Instant::now());
                self.status = "服务运行中".to_string();
                self.log(&format!("已启动: {} {}", server, args.join(" ")));
            }
            Err(e) => self.log(&format!("启动失败: {e}")),
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
            self.pid = None;
            self.started_at = None;
            self.status = "未运行".to_string();
            self.log("已停止");
        } else {
            self.log("没有本窗口启动的进程");
        }
    }

    fn kill_all_servers(&mut self) {
        let output = Command::new("taskkill.exe")
            .args(["/IM", "llama-server.exe", "/T", "/F"])
            .output();
        self.child = None;
        self.pid = None;
        self.started_at = None;
        self.status = "未运行".to_string();
        match output {
            Ok(out) if out.status.success() => self.log("已请求关闭全部 llama-server.exe"),
            Ok(out) => {
                let stderr = decode_bytes(&out.stderr);
                self.log(if stderr.trim().is_empty() {
                    "没有找到可关闭的 llama-server.exe"
                } else {
                    stderr.trim()
                });
            }
            Err(e) => self.log(&format!("执行 taskkill 失败: {e}")),
        }
    }

    fn build_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        push_arg(&mut args, "--host", &self.cfg.host);
        push_arg(&mut args, "--port", &self.cfg.port);
        if self.cfg.mode.contains("路由") {
            push_arg(&mut args, "--models-preset", &self.cfg.router);
            push_arg(&mut args, "--models-max", &self.cfg.max_models);
            push_arg(&mut args, "--sleep-idle-seconds", &self.cfg.idle);
        } else {
            push_arg(&mut args, "-m", &self.cfg.model_file);
            push_arg(&mut args, "-c", &self.cfg.ctx);
            push_arg(&mut args, "-np", &self.cfg.parallel);
            push_arg(&mut args, "--temp", &self.cfg.temperature);
            push_arg(&mut args, "--top-p", &self.cfg.top_p);
            push_arg(&mut args, "--top-k", &self.cfg.top_k);
            push_arg(&mut args, "--min-p", &self.cfg.min_p);
            if !self.cfg.mmproj.trim().is_empty() {
                push_arg(&mut args, "--mmproj", &self.cfg.mmproj);
            }
        }
        if self.cfg.flash {
            args.push("-fa".to_string());
        }
        if !self.cfg.context_shift {
            args.push("--no-context-shift".to_string());
        }
        args.extend(split_args(&self.cfg.extra));
        args
    }

    fn tick(&mut self) {
        if let Some(child) = self.child.as_mut() {
            if let Ok(Some(_)) = child.try_wait() {
                self.child = None;
                self.pid = None;
                self.started_at = None;
                self.status = "已退出".to_string();
            }
        }
        if self.child.is_some() && self.port_online() {
            self.status = "服务运行中".to_string();
        } else if self.child.is_some() {
            self.status = "启动中".to_string();
        } else if self.port_online() {
            self.status = "端口被占用".to_string();
        } else if matches!(
            self.status.as_str(),
            "端口在线" | "端口被占用" | "启动中" | "服务运行中"
        ) {
            self.status = "未运行".to_string();
        }
        if self.last_vram_check.elapsed() >= Duration::from_secs(5) {
            self.vram = detect_vram().unwrap_or_else(|| "-".to_string());
            self.last_vram_check = Instant::now();
        }
        if self.last_model_scan.elapsed() >= Duration::from_secs(MODEL_SCAN_INTERVAL_SECS) {
            self.refresh_models();
        }
        self.update_log();
    }

    fn port_online(&self) -> bool {
        let host = if self.cfg.host == "0.0.0.0" {
            "127.0.0.1"
        } else {
            &self.cfg.host
        };
        let addr = format!("{}:{}", host, self.cfg.port);
        if let Ok(mut addrs) = addr.to_socket_addrs() {
            if let Some(addr) = addrs.next() {
                return TcpStream::connect_timeout(&addr, Duration::from_millis(220)).is_ok();
            }
        }
        false
    }

    fn update_log(&mut self) {
        if !self.log_path.exists() {
            return;
        }
        if let Ok(bytes) = fs::read(&self.log_path) {
            let mut text = decode_bytes(&bytes);
            if text.len() > 28000 {
                text = text[text.len() - 28000..].to_string();
            }
            self.log_text = text;
        }
    }

    fn append_log_header(&self, server: &str, args: &[String]) {
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
        {
            let _ = writeln!(f, "llamaStudio");
            let _ = writeln!(f, "命令: {} {}", server, args.join(" "));
            let _ = writeln!(f);
        }
    }

    fn copy_api(&mut self) {
        let api = format!("http://{}:{}/v1", self.cfg.host, self.cfg.port);
        let result = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-Command",
                "Set-Clipboard -Value $args[0]",
                &api,
            ])
            .status();
        match result {
            Ok(status) if status.success() => self.log(&format!("已复制 API 地址: {api}")),
            Ok(status) => self.log(&format!("复制 API 地址失败，退出码: {status}")),
            Err(e) => self.log(&format!("复制 API 地址失败: {e}")),
        }
    }

    fn open_url(&mut self, url: &str) {
        let result = Command::new("cmd.exe")
            .args(["/C", "start", "", url])
            .status();
        match result {
            Ok(status) if status.success() => self.log("已打开下载页面"),
            Ok(status) => self.log(&format!("打开下载页面失败，退出码: {status}")),
            Err(e) => self.log(&format!("打开下载页面失败: {e}")),
        }
    }

    fn save_config_quietly(&self) {
        let _ = self.cfg.save(&self.root);
    }

    fn log(&mut self, text: &str) {
        if self.log_text.len() > 30000 {
            self.log_text = self.log_text[self.log_text.len() - 18000..].to_string();
        }
        self.log_text.push_str(text.trim());
        self.log_text.push_str("\r\n");
    }

    fn is_running_like(&self) -> bool {
        self.child.is_some() && self.status.contains("运行")
    }

    fn uptime(&self) -> String {
        let Some(start) = self.started_at else {
            return "00:00:00".to_string();
        };
        let secs = start.elapsed().as_secs();
        format!(
            "{:02}:{:02}:{:02}",
            secs / 3600,
            (secs / 60) % 60,
            secs % 60
        )
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
        }
    }
}

#[derive(Debug, Deserialize)]
struct IpcMessage {
    cmd: String,
    key: Option<String>,
    value: Option<serde_json::Value>,
}

#[derive(Debug)]
enum UserEvent {
    Ipc(String),
    Tick,
    Minimize,
    Maximize,
    Drag,
    Close,
    MouseDown(i32, i32),
    MouseMove(i32, i32),
}

#[derive(Debug)]
enum HitTest {
    Client,
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl HitTest {
    fn drag_resize(&self, window: &Window) {
        let direction = match self {
            HitTest::Left => ResizeDirection::West,
            HitTest::Right => ResizeDirection::East,
            HitTest::Top => ResizeDirection::North,
            HitTest::Bottom => ResizeDirection::South,
            HitTest::TopLeft => ResizeDirection::NorthWest,
            HitTest::TopRight => ResizeDirection::NorthEast,
            HitTest::BottomLeft => ResizeDirection::SouthWest,
            HitTest::BottomRight => ResizeDirection::SouthEast,
            HitTest::Client => return,
        };
        let _ = window.drag_resize_window(direction);
    }

    fn cursor(&self, window: &Window) {
        let cursor = match self {
            HitTest::Left => CursorIcon::WResize,
            HitTest::Right => CursorIcon::EResize,
            HitTest::Top => CursorIcon::NResize,
            HitTest::Bottom => CursorIcon::SResize,
            HitTest::TopLeft => CursorIcon::NwResize,
            HitTest::TopRight => CursorIcon::NeResize,
            HitTest::BottomLeft => CursorIcon::SwResize,
            HitTest::BottomRight => CursorIcon::SeResize,
            HitTest::Client => CursorIcon::Default,
        };
        window.set_cursor_icon(cursor);
    }
}

fn main() -> wry::Result<()> {
    let root = find_project_root();
    let mut app = AppState::new(root);
    let initial = serde_json::to_string(&app.snapshot()).unwrap_or_else(|_| "{}".to_string());
    let html = HTML_TEMPLATE.replace("__INITIAL_STATE__", &initial);

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let timer_proxy = event_loop.create_proxy();
    thread::spawn(move || loop {
        thread::sleep(Duration::from_millis(TIMER_MS));
        if timer_proxy.send_event(UserEvent::Tick).is_err() {
            break;
        }
    });

    let window = WindowBuilder::new()
        .with_title("llamaStudio")
        .with_decorations(false)
        .with_resizable(true)
        .with_window_icon(Some(app_icon()))
        .with_inner_size(LogicalSize::new(APP_W, APP_H))
        .with_min_inner_size(LogicalSize::new(MIN_W, MIN_H))
        .build(&event_loop)
        .unwrap();

    let handler = move |req: Request<String>| {
        let body = req.body();
        if let Ok(parsed) = serde_json::from_str::<IpcMessage>(body) {
            match parsed.cmd.as_str() {
                "minimize" => {
                    let _ = proxy.send_event(UserEvent::Minimize);
                }
                "maximize" => {
                    let _ = proxy.send_event(UserEvent::Maximize);
                }
                "drag" => {
                    let _ = proxy.send_event(UserEvent::Drag);
                }
                "close" => {
                    let _ = proxy.send_event(UserEvent::Close);
                }
                "mousedown" => {
                    let x = parsed
                        .value
                        .as_ref()
                        .and_then(|v| v.get("x"))
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0) as i32;
                    let y = parsed
                        .value
                        .as_ref()
                        .and_then(|v| v.get("y"))
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0) as i32;
                    let _ = proxy.send_event(UserEvent::MouseDown(x, y));
                }
                "mousemove" => {
                    let x = parsed
                        .value
                        .as_ref()
                        .and_then(|v| v.get("x"))
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0) as i32;
                    let y = parsed
                        .value
                        .as_ref()
                        .and_then(|v| v.get("y"))
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0) as i32;
                    let _ = proxy.send_event(UserEvent::MouseMove(x, y));
                }
                _ => {
                    let _ = proxy.send_event(UserEvent::Ipc(body.clone()));
                }
            }
        }
    };

    let webview = WebViewBuilder::new()
        .with_html(html)
        .with_ipc_handler(handler)
        .with_accept_first_mouse(true)
        .build(&window)?;
    let mut webview = Some(webview);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => push_state(webview.as_ref(), &app),
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            }
            | Event::UserEvent(UserEvent::Close) => {
                app.stop();
                let _ = webview.take();
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::Minimize) => window.set_minimized(true),
            Event::UserEvent(UserEvent::Maximize) => window.set_maximized(!window.is_maximized()),
            Event::UserEvent(UserEvent::Drag) => {
                let _ = window.drag_window();
            }
            Event::UserEvent(UserEvent::MouseDown(x, y)) => {
                hit_test(&window, x, y).drag_resize(&window)
            }
            Event::UserEvent(UserEvent::MouseMove(x, y)) => hit_test(&window, x, y).cursor(&window),
            Event::UserEvent(UserEvent::Tick) => {
                app.tick();
                push_state(webview.as_ref(), &app);
            }
            Event::UserEvent(UserEvent::Ipc(body)) => {
                if let Ok(message) = serde_json::from_str::<IpcMessage>(&body) {
                    app.handle_ipc(message);
                    push_state(webview.as_ref(), &app);
                }
            }
            _ => {}
        }
    });
}

fn push_state(webview: Option<&wry::WebView>, app: &AppState) {
    let Some(webview) = webview else {
        return;
    };
    if let Ok(json) = serde_json::to_string(&app.snapshot()) {
        let _ = webview.evaluate_script(&format!("window.llamaStudioSetState({json});"));
    }
}

fn hit_test(window: &Window, x: i32, y: i32) -> HitTest {
    let size = window.inner_size();
    let scale = window.scale_factor();
    let inset = (6.0 * scale).round() as i32;
    let right = size.width as i32;
    let bottom = size.height as i32;
    let left_edge = x < inset;
    let right_edge = x >= right - inset;
    let top_edge = y < inset;
    let bottom_edge = y >= bottom - inset;
    match (left_edge, right_edge, top_edge, bottom_edge) {
        (true, _, true, _) => HitTest::TopLeft,
        (_, true, true, _) => HitTest::TopRight,
        (true, _, _, true) => HitTest::BottomLeft,
        (_, true, _, true) => HitTest::BottomRight,
        (true, _, _, _) => HitTest::Left,
        (_, true, _, _) => HitTest::Right,
        (_, _, true, _) => HitTest::Top,
        (_, _, _, true) => HitTest::Bottom,
        _ => HitTest::Client,
    }
}

fn app_icon() -> Icon {
    let size = 32u32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let rounded = x < 4 && y < 4
                || x >= size - 4 && y < 4
                || x < 4 && y >= size - 4
                || x >= size - 4 && y >= size - 4;
            if rounded {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                rgba.extend_from_slice(&[20, 126, 251, 255]);
            }
        }
    }
    Icon::from_rgba(rgba, size, size).unwrap()
}

fn open_file_dialog(title: &str, filter: &str, current: &str) -> Option<String> {
    unsafe {
        let mut buf = vec![0u16; 32768];
        let current_w = wide(current);
        for (i, ch) in current_w.iter().copied().enumerate().take(buf.len() - 1) {
            buf[i] = ch;
        }
        let filter_w: Vec<u16> = filter.encode_utf16().collect();
        let title_w = wide(title);
        let mut ofn = OPENFILENAMEW {
            l_struct_size: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwnd_owner: 0,
            h_instance: 0,
            lpstr_filter: filter_w.as_ptr(),
            lpstr_custom_filter: std::ptr::null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: buf.as_mut_ptr(),
            n_max_file: buf.len() as u32,
            lpstr_file_title: std::ptr::null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: std::ptr::null(),
            lpstr_title: title_w.as_ptr(),
            flags: 0x00001000 | 0x00000800,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: std::ptr::null(),
            l_cust_data: 0,
            lpfn_hook: std::ptr::null_mut(),
            lp_template_name: std::ptr::null(),
            pv_reserved: std::ptr::null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };
        if GetOpenFileNameW(&mut ofn) == 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

fn find_project_root() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
    for path in exe.ancestors() {
        if path.join("llamaStudio").exists() || path.join("models").exists() {
            return path.to_path_buf();
        }
        if path.file_name().map(|n| n == "LLM").unwrap_or(false) {
            return path.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn find_first_gguf(dir: &Path) -> Option<String> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_first_gguf(&path) {
                return Some(found);
            }
        } else if path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("gguf"))
            .unwrap_or(false)
        {
            return Some(path.to_string_lossy().to_string());
        }
    }
    None
}

fn scan_model_dir(dir: &str) -> ModelScan {
    let root = Path::new(dir);
    if !root.exists() {
        return ModelScan {
            models: Vec::new(),
            mmproj_count: 0,
            message: "模型目录不存在".to_string(),
        };
    }
    if !root.is_dir() {
        return ModelScan {
            models: Vec::new(),
            mmproj_count: 0,
            message: "模型目录不是文件夹".to_string(),
        };
    }

    let mut models = Vec::new();
    let mut mmproj_count = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if !is_gguf(&path) {
                continue;
            }
            if is_mmproj_file(&path) {
                mmproj_count += 1;
                continue;
            }
            if models.len() >= MODEL_SCAN_LIMIT {
                continue;
            }
            if let Some(model) = scanned_model(root, &path) {
                models.push(model);
            }
        }
    }
    models.sort_by(|a, b| a.folder.cmp(&b.folder).then_with(|| a.name.cmp(&b.name)));

    let mut message = format!("已扫描 {} 个可用模型", models.len());
    if mmproj_count > 0 {
        message.push_str(&format!("，另有 {} 个 mmproj", mmproj_count));
    }
    if models.len() >= MODEL_SCAN_LIMIT {
        message.push_str("，结果已截断");
    }
    ModelScan {
        models,
        mmproj_count,
        message,
    }
}

fn scanned_model(root: &Path, path: &Path) -> Option<ScannedModel> {
    let metadata = fs::metadata(path).ok()?;
    let name = path.file_stem()?.to_string_lossy().to_string();
    let folder = path
        .parent()
        .and_then(|parent| parent.strip_prefix(root).ok())
        .map(|relative| {
            let text = relative.to_string_lossy().to_string();
            if text.trim().is_empty() {
                ".".to_string()
            } else {
                text
            }
        })
        .unwrap_or_else(|| ".".to_string());
    let modified_ts = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    Some(ScannedModel {
        quant: extract_quant(&name),
        name,
        path: path.to_string_lossy().to_string(),
        folder,
        size_bytes: metadata.len(),
        modified_ts,
    })
}

fn is_gguf(path: &Path) -> bool {
    path.extension()
        .map(|ext| ext.eq_ignore_ascii_case("gguf"))
        .unwrap_or(false)
}

fn is_mmproj_file(path: &Path) -> bool {
    path.file_stem()
        .map(|name| name.to_string_lossy().to_ascii_lowercase().contains("mmproj"))
        .unwrap_or(false)
}

fn same_path(left: &str, right: &str) -> bool {
    normalize_path(left) == normalize_path(right)
}

fn normalize_path(path: &str) -> String {
    path.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn extract_quant(name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    for segment in upper.split(|ch: char| ch == '-' || ch == '.' || ch.is_whitespace()) {
        if matches!(segment, "F16" | "BF16" | "F32") {
            return segment.to_string();
        }
        if let Some(index) = find_quant_start(segment) {
            return segment[index..].to_string();
        }
    }
    "未知".to_string()
}

fn find_quant_start(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    for index in 0..bytes.len().saturating_sub(1) {
        if bytes[index] == b'Q' && bytes[index + 1].is_ascii_digit() {
            return Some(index);
        }
    }
    None
}

fn resolve_server(text: &str) -> String {
    let path = Path::new(text);
    if path.is_dir() {
        let server = path.join("llama-server.exe");
        if server.exists() {
            return server.to_string_lossy().to_string();
        }
    }
    text.to_string()
}

fn value_or(model: Option<&RouteModel>, key: &str, default: &str) -> String {
    model
        .and_then(|m| m.values.get(&key.to_ascii_lowercase()).cloned())
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn take(values: &HashMap<String, String>, key: &str, fallback: &str) -> String {
    values
        .get(key)
        .cloned()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

fn take_any(values: &HashMap<String, String>, keys: &[&str], fallback: &str) -> String {
    keys.iter()
        .find_map(|key| values.get(*key))
        .cloned()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

fn parse_ini(text: &str) -> HashMap<String, String> {
    text.lines().filter_map(split_key_value).collect()
}

fn split_key_value(line: &str) -> Option<(String, String)> {
    let (k, v) = line.split_once('=')?;
    Some((k.trim().to_ascii_lowercase(), v.trim().to_string()))
}

fn is_on(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn push_arg(args: &mut Vec<String>, key: &str, value: &str) {
    if !value.trim().is_empty() {
        args.push(key.to_string());
        args.push(value.trim().to_string());
    }
}

fn split_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for ch in text.chars() {
        match ch {
            '"' => quoted = !quoted,
            ' ' | '\t' if !quoted => {
                if !current.is_empty() {
                    args.push(current.clone());
                    current.clear();
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

fn unix_stamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(0))
        .as_secs()
}

fn detect_vram() -> Option<String> {
    let output = Command::new(nvidia_smi_path())
        .args([
            "--query-gpu=memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let mut used_mib = 0.0;
    let mut total_mib = 0.0;
    for line in decode_bytes(&output.stdout).lines() {
        let mut parts = line.split(',');
        let Some(used) = parts.next().and_then(parse_mib) else {
            continue;
        };
        let Some(total) = parts.next().and_then(parse_mib) else {
            continue;
        };
        used_mib += used;
        total_mib += total;
    }
    if total_mib <= 0.0 {
        return None;
    }
    Some(format!(
        "{:.1}G / {:.1}G",
        used_mib / 1024.0,
        total_mib / 1024.0
    ))
}

fn nvidia_smi_path() -> String {
    [
        "C:\\Windows\\System32\\nvidia-smi.exe",
        "C:\\Program Files\\NVIDIA Corporation\\NVSMI\\nvidia-smi.exe",
    ]
    .iter()
    .find(|path| Path::new(path).exists())
    .unwrap_or(&"nvidia-smi")
    .to_string()
}

fn parse_mib(text: &str) -> Option<f64> {
    text.trim().split_whitespace().next()?.parse::<f64>().ok()
}

fn short_model_name(route_model: &str, model_file: &str) -> String {
    if !route_model.trim().is_empty() && !route_model.contains("server 未运行") {
        route_model.to_string()
    } else {
        Path::new(model_file)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "未选择模型".to_string())
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn decode_bytes(bytes: &[u8]) -> String {
    if let Ok(text) = String::from_utf8(bytes.to_vec()) {
        return text;
    }
    decode_ansi(bytes)
}

#[cfg(windows)]
fn decode_ansi(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    unsafe {
        let len = MultiByteToWideChar(
            0,
            0,
            bytes.as_ptr() as *const i8,
            bytes.len() as i32,
            std::ptr::null_mut(),
            0,
        );
        if len <= 0 {
            return String::from_utf8_lossy(bytes).to_string();
        }
        let mut wide = vec![0u16; len as usize];
        let written = MultiByteToWideChar(
            0,
            0,
            bytes.as_ptr() as *const i8,
            bytes.len() as i32,
            wide.as_mut_ptr(),
            len,
        );
        if written <= 0 {
            String::from_utf8_lossy(bytes).to_string()
        } else {
            String::from_utf16_lossy(&wide[..written as usize])
        }
    }
}

#[cfg(not(windows))]
fn decode_ansi(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

#[derive(Clone)]
struct RouteModel {
    name: String,
    values: HashMap<String, String>,
}

struct RouterConfig {
    models: Vec<RouteModel>,
    flash: bool,
}

impl RouterConfig {
    fn read(path: &Path) -> Self {
        let text = fs::read_to_string(path).unwrap_or_default();
        let mut models = Vec::new();
        let mut current = String::new();
        let mut values = HashMap::new();
        let mut global = false;
        let mut flash = false;
        for raw in text.lines() {
            let line = raw.trim();
            if line.starts_with('[') && line.ends_with(']') {
                if !current.is_empty() && current != "*" {
                    models.push(RouteModel {
                        name: current.clone(),
                        values: values.clone(),
                    });
                }
                values.clear();
                current = line
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .to_string();
                global = current == "*";
                continue;
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = split_key_value(line) {
                if global && k.eq_ignore_ascii_case("flash-attn") {
                    flash = is_on(&v);
                } else if !global && !current.is_empty() {
                    values.insert(k.to_ascii_lowercase(), v);
                }
            }
        }
        if !current.is_empty() && current != "*" {
            models.push(RouteModel {
                name: current,
                values,
            });
        }
        Self { models, flash }
    }

    fn first_model(&self) -> Option<RouteModel> {
        self.models.first().cloned()
    }
}
