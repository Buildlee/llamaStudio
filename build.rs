use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/app.rc");

    if env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }

    let Some(rc) = find_rc() else {
        println!("cargo:warning=未找到 rc.exe，Windows exe 将不会嵌入应用图标");
        return;
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let res = out_dir.join("app.res");
    let status = Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg("assets/app.rc")
        .status();

    match status {
        Ok(status) if status.success() => {
            println!("cargo:rustc-link-arg={}", res.display());
        }
        Ok(status) => {
            println!("cargo:warning=编译图标资源失败，rc.exe 退出码: {status}");
        }
        Err(err) => {
            println!("cargo:warning=执行 rc.exe 失败: {err}");
        }
    }
}

fn find_rc() -> Option<PathBuf> {
    if let Ok(path) = env::var("LLAMASTUDIO_RC") {
        let path = PathBuf::from(path);
        if path.exists() {
            return Some(path);
        }
    }

    let roots = [
        r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\rc.exe",
        r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.22621.0\x64\rc.exe",
    ];
    roots.iter().map(PathBuf::from).find(|path| path.exists())
}
