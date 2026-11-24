# 虚拟货币日志

「虚拟日记」的 Rust 桌面应用源码。支持 Binance、OKX、Gate 现货行情、硬件钱包持仓、人民币总市值与底部迷你行情栏。账户持仓由用户手动维护。总市值显示遮挡属于界面功能，持仓文件仍由本机保存。

## 本机开发

使用稳定版 Rust。运行 `cargo test --locked` 执行持仓汇总和行情解析测试，运行 `cargo run --locked` 启动开发版。

Windows 可使用 `x86_64-pc-windows-gnu` 目标构建。发布时用 Inno Setup 6 编译 `packaging/windows.iss`，传入 `BuildExe` 和 `ReleaseDirectory` 两个定义。

macOS 在安装 Apple 命令行工具的 Mac 上运行 `bash packaging/macos.sh`，生成包含 Intel 与 Apple Silicon 的安装包。安装包未经过 Apple 公证。

GitHub Actions 里的「构建安装包」可以手动运行，也会在推送 `v*` 标签时运行。构建产物会出现在对应工作流运行页。

## 配置兼容

Windows 继续读取 `%LOCALAPPDATA%/BTC Desktop/positions.json`。macOS 读取 `~/Library/Application Support/BTC Desktop/positions.json`。仓库只含程序和打包资产。Noto Sans SC 的授权说明在 `assets/OFL.txt`。
