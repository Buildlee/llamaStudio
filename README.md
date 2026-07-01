# llamaStudio

llamaStudio 是一个 Windows 桌面控制台，用来管理本机的 llama.cpp 服务。

它负责配置 `llama-server` 路径、选择 GGUF 模型、调整常用启动参数、启动或停止服务、查看日志和 API 地址。项目不包含 llama.cpp 可执行文件，也不包含任何模型文件。

## 功能

- 启动、停止当前窗口创建的 `llama-server`
- 一键关闭本机所有 `llama-server.exe`
- 配置 host、port、模型目录、模型文件、mmproj 和路由配置
- 自动扫描模型目录下可用于 llama.cpp 的 `.gguf` 主模型
- 单独统计 `mmproj`，避免把投影文件误当作主模型
- 查看 API 地址、PID、端口、显存和运行日志
- 支持深色、浅色主题
- Windows exe 内置应用图标

## 构建

先安装 Rust stable MSVC 工具链，然后运行：

```powershell
git clone https://github.com/Buildlee/llamaStudio.git
cd llamaStudio
.\build.ps1
```

构建成功后，exe 会输出到：

```text
dist\llamaStudio.exe
```

也可以直接使用 Cargo：

```powershell
cargo build --release
```

## 配置文件

真实配置文件是 `llamaStudio\config.ini`。它通常包含本机路径，例如 llama.cpp 目录、模型目录和路由配置路径，所以默认不提交到 Git。

仓库里提供了 `config.template.ini`。需要手动准备配置时，可以复制一份：

```powershell
New-Item -ItemType Directory -Force -Path .\llamaStudio
Copy-Item .\config.template.ini .\llamaStudio\config.ini
```

然后改里面这几项：

- `llama`：`llama-server.exe` 的路径
- `model_dir`：模型目录
- `model_file`：默认 GGUF 主模型
- `router`：路由配置文件，可选
- `port`：本地服务端口

也可以直接在软件界面里填写路径和参数，点击保存后会自动生成 `llamaStudio\config.ini`。

## 打包

发布时建议只打包 exe、说明文件、许可证和配置模板，不要上传 WebView2 缓存、模型文件或编译目录。

```powershell
.\build.ps1
Compress-Archive -Force -Path dist\llamaStudio.exe,README.md,LICENSE,config.template.ini,assets\app-preview.png -DestinationPath release\llamaStudio-v0.1.0-windows-x64.zip
```

## 需要用户自行准备

- `llama-server.exe`
- GGUF 模型文件
- 可选的 `mmproj` 文件
- 可选的 `router_models.ini`

## 许可证

本项目使用 GPL-3.0-or-later 许可证。源码可以自由使用、修改和分发；分发修改版时，需要继续公开对应源码。
