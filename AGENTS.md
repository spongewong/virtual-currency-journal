# Virtual Currency Journal (`virtual-diary`) — Agent Guide

本文件随 Git 仓库同步到云端，用于在**任意一台安装了 Antigravity 的机器**上自动共享项目上下文、构建规范与多机协作流程。

## 1. 沟通与协作偏好
- 默认使用**中文**回复用户。
- 本项目使用 GitHub（`git@github.com:spongewong/virtual-currency-journal.git`）作为多机同步的唯一真相源。
- **多机协同规则**：
  - 每次开始新任务前，先检查 `git status` 并运行 `git pull --rebase` 获取其他机器上的最新提交。
  - 如果两台机器需要**同时**开发不同功能，请在各自机器上创建独立分支（如 `feat/<topic>`），完成后再合并回 `main`，避免冲突。
  - 完成代码修改并通过检查后，主动提醒或协助用户提交并 `git push`。
  - 严禁将 `positions.json`、`.env` 或任何 API Key（OpenAI / Gemini）提交到 Git；严禁对 `main` 执行强制推送（`git push --force`）。
  - 不要把工作副本放在 Dropbox / iCloud / OneDrive 等网盘目录中（防止 `target/` 同步膨胀与 `.git` 索引损坏）。

## 2. 项目概览与模块架构
`virtual-diary` 是一个基于 Rust + `eframe`/`egui` 的加密货币交易日记与行情分析桌面应用（Obsidian Bento 深色风格）。

- `src/main.rs`：主界面布局、Bento 卡片、分段导航、浮动 Dock、AI 解读弹窗、异步中文字体加载。
- `src/model.rs`：持仓与账本核心模型、`PortfolioCache`（O(1) 帧读取缓存）、精确买卖排序与已实现盈亏计算。
- `src/wyckoff.rs`：专业级威科夫分析引擎（结构箱体识别 `locate_range`、Phase A–E 事件、量价努力与结果、实时日内量能折算 `read_live`、受 ATR 约束的合理目标位）。
- `src/chart.rs`：K 线图表引擎（增量 EMA、成交量柱状图 + MA20、实时最新价标签、双轴十字光标、OHLCV 浮窗、左键拖拽平移）。
- `src/analysis.rs`：AI 行情解读（支持 OpenAI 与 Google Gemini API、`x-goog-api-key` 认证、`GEMINI_API_KEY`/`GOOGLE_API_KEY` 环境变量、敏感密钥内存清理）及成交量热力图数据。
- `src/market.rs`：多周期行情拉取调度器（Gate / 交易所接口、优雅退出信号）。
- `src/glass.rs`：基于 1/4 分辨率 FBO 与两步可分离高斯模糊的毛玻璃着色器渲染。
- `src/purchase.rs` / `src/purchase_ocr.rs`：交易所截图导入与 OCR 订单方向/金额/日期解析。
- `src/rebuy.rs` / `src/patterns.rs`：复买测算与形态识别辅助模块。
- `src/lib.rs`：无头核心交易引擎库入口，导出 `exchange`、`risk`、`paper`、`sentinel` 模块及共享路径/代理工具。
- `src/exchange.rs`：统一交易所对接层（Gate.io、Binance、OKX 的 K 线、订单簿抓取与 HMAC-SHA256/SHA512/Base64 下单签名；默认 Dry-Run，实盘需显式二次解锁 `VIRTUAL_DIARY_ALLOW_LIVE=1`）。
- `src/risk.rs`：风控与仓位管理模块（单笔风险自动算仓、敞口上限、最大回撤与日亏熔断、杠杆上限与逐仓强平价安全缓冲校验）。
- `src/paper.rs`：本地 SQLite（`rusqlite` bundled）模拟盘引擎（持仓/挂单/成交/资金曲线/哨兵信号审计与订单簿 VWAP 滑点/SL/TP/强平撮合）。
- `src/sentinel.rs` / `src/bin/sentinel.rs`：AI 决策与 24/7 无头哨兵（Playbook 结构化 Prompt、行情+资讯上下文聚合、Gemini/DeepSeek/OpenAI 与本地规则降级、风控门禁及 `virtual-diary-sentinel` CLI）。
- `src/paper_ui.rs`：桌面端「模拟盘 / 哨兵」标签页 UI（账户总览、资金曲线绘制、实时风控预检、三所 Dry-Run 签名演练、24/7 后台哨兵控制）。
- `packaging/macos.sh`：macOS Universal 打包脚本（动态读取 `Cargo.toml` 版本号，同时打包 `virtual-diary` 桌面端与 `virtual-diary-sentinel` 24/7 CLI 哨兵，并在安装后自动软链到 `/usr/local/bin/virtual-diary-sentinel`）。

## 3. 构建、测试与质量门禁
提交或推送前，务必确保以下命令全部通过（若环境变量未包含 Cargo，先执行 `export PATH="$HOME/.cargo/bin:$PATH"`）：

```bash
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --locked
```

无头服务器（Linux / CI）仅编译测试核心交易与 24/7 哨兵：
```bash
cargo test --no-default-features --locked
cargo clippy --no-default-features --all-targets --locked -- -D warnings
cargo build --no-default-features --bin virtual-diary-sentinel --release --locked
```

运行预览：
```bash
cargo run --locked
# 或启动独立 24/7 CLI 哨兵：
cargo run --no-default-features --locked --bin virtual-diary-sentinel -- run --symbols BTC,ETH,SOL --exchange binance --playbook trend --interval 60
```
