//! Headless 24/7 CLI Sentinel & Paper Trading runner (`virtual-diary-sentinel`).
//!
//! Can be compiled without GUI dependencies on Linux servers:
//!   cargo build --no-default-features --bin virtual-diary-sentinel --release --locked

use chrono::Utc;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{atomic::AtomicBool, Arc};
use virtual_diary::exchange::{
    build_signed_order_request, ExchangeClient, ExchangeCredentials, ExchangeKind, KlineInterval,
    OrderRequest, OrderSide, OrderType, TimeInForce,
};
use virtual_diary::paper::{PaperEngine, PaperOrderRequest};
use virtual_diary::risk::PositionSide;
use virtual_diary::sentinel::{
    AiCredentials, AiProviderKind, PlaybookKind, SentinelConfig, SentinelRunner,
};

fn print_help() {
    println!(
        "virtual-diary-sentinel — 24/7 AI 哨兵与模拟盘 CLI\n\
         \n\
         用法:\n\
           virtual-diary-sentinel run [选项]            启动 24/7 巡检哨兵（或 --once 单次巡检）\n\
           virtual-diary-sentinel status [--db PATH]    查看模拟盘权益、持仓、风控熔断与最新信号\n\
           virtual-diary-sentinel order [选项]          向模拟盘提交手工测试单\n\
           virtual-diary-sentinel dry-run-sign [选项]   生成 Gate/Binance/OKX 下单签名演练报文（不发实盘）\n\
           virtual-diary-sentinel reset [--capital N]   重置模拟盘资金与持仓\n\
         \n\
         run 常用选项:\n\
           --symbols BTC,ETH,SOL     监控标的列表（默认 BTC,ETH,SOL）\n\
           --exchange binance|okx|gate  首选交易所（默认 binance）\n\
           --timeframe 1m|5m|15m|1h|4h|1d  分析周期（默认 1h）\n\
           --playbook trend|reversion|defensive  Playbook 策略（默认 trend）\n\
           --provider auto|gemini|deepseek|openai|rule  决策引擎（默认 auto）\n\
           --interval 60             巡检间隔秒数（默认 60）\n\
           --once                    仅执行一轮巡检后退出\n\
           --dry-run-sign            开仓时附带输出交易所签名 Dry-Run 报文\n\
           --db PATH                 自定义 SQLite 数据库路径\n\
           --proxy URL               可选 HTTP/HTTPS 代理"
    );
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].clone())
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn db_path_from_args(args: &[String]) -> PathBuf {
    arg_value(args, "--db")
        .map(PathBuf::from)
        .unwrap_or_else(virtual_diary::default_paper_db_path)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || has_flag(&args, "-h") || has_flag(&args, "--help") {
        print_help();
        return;
    }

    let cmd = args[0].as_str();
    let rest = &args[1..];
    let result = match cmd {
        "run" => cmd_run(rest),
        "status" => cmd_status(rest),
        "order" => cmd_order(rest),
        "dry-run-sign" => cmd_dry_run_sign(rest),
        "reset" => cmd_reset(rest),
        other => Err(format!("未知子命令: {other}（运行 --help 查看用法）")),
    };

    if let Err(err) = result {
        eprintln!("[ERROR] {err}");
        std::process::exit(1);
    }
}

fn cmd_run(args: &[String]) -> Result<(), String> {
    let db_path = db_path_from_args(args);
    let paper = PaperEngine::open(&db_path)?;

    let mut cfg = SentinelConfig::default();
    if let Some(syms) = arg_value(args, "--symbols") {
        let parsed: Vec<String> = syms
            .split(',')
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
        if !parsed.is_empty() {
            cfg.symbols = parsed;
        }
    }
    if let Some(ex) = arg_value(args, "--exchange").and_then(|s| ExchangeKind::parse(&s)) {
        cfg.exchange = ex;
    }
    if let Some(tf) = arg_value(args, "--timeframe").and_then(|s| KlineInterval::parse(&s)) {
        cfg.interval = tf;
    }
    if let Some(pb) = arg_value(args, "--playbook").and_then(|s| PlaybookKind::parse(&s)) {
        cfg.playbook = pb;
    }
    if let Some(pr) = arg_value(args, "--provider").and_then(|s| AiProviderKind::parse(&s)) {
        cfg.provider = pr;
    }
    if let Some(secs) = arg_value(args, "--interval").and_then(|s| s.parse::<u64>().ok()) {
        cfg.poll_interval_secs = secs.max(10);
    }
    cfg.sign_exchange_dry_run = has_flag(args, "--dry-run-sign");
    cfg.manual_proxy = arg_value(args, "--proxy");

    let creds = AiCredentials::load_default();
    println!(
        "[SENTINEL] 启动成功 | DB={} | 交易所={} | 标的={:?} | 周期={} | 策略={} | 引擎={}",
        db_path.display(),
        cfg.exchange.label(),
        cfg.symbols,
        cfg.interval.label(),
        cfg.playbook.label(),
        cfg.provider.label()
    );

    let mut runner = SentinelRunner::new(cfg, creds);
    if has_flag(args, "--once") {
        let reports = runner.run_cycle(&paper);
        print_cycle_reports(&reports);
        return Ok(());
    }

    let stop = Arc::new(AtomicBool::new(false));
    runner.run_forever(&paper, stop, |reports| {
        print_cycle_reports(&reports);
    });
    Ok(())
}

fn print_cycle_reports(reports: &[virtual_diary::sentinel::CycleReport]) {
    let ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC");
    println!("=== 哨兵巡检 [{ts}] ===");
    for r in reports {
        println!(
            "  {} ({}) @ {:.4} | 信号={} ({:.0}%, {}) | 风控={} | 状态={}",
            r.symbol,
            r.exchange.label(),
            r.price,
            r.signal.action.label(),
            r.signal.confidence * 100.0,
            r.signal.provider_used,
            if r.risk_approved { "PASS" } else { "BLOCK" },
            r.execution_status
        );
        if !r.signal.rationale.is_empty() {
            println!("    依据: {}", r.signal.rationale);
        }
        if !r.risk_notes.is_empty() {
            println!("    风控备注: {}", r.risk_notes.join("；"));
        }
        for ev in &r.tick_events {
            println!("    撮合事件: {ev:?}");
        }
        if let Some(ref sig) = r.dry_run_signature {
            println!("    签名演练: {sig}");
        }
    }
}

fn cmd_status(args: &[String]) -> Result<(), String> {
    let db_path = db_path_from_args(args);
    let paper = PaperEngine::open(&db_path)?;
    let sum = paper.account_summary(&HashMap::new())?;
    let positions = paper.open_positions()?;
    let signals = paper.recent_signals(5)?;

    println!("数据库: {}", db_path.display());
    println!(
        "总权益: ${:.2} (初始 ${:.2} | 收益率 {:+.2}%) | 可用现金: ${:.2} | 已实现盈亏: {:+.2}",
        sum.equity,
        sum.account.initial_capital,
        sum.total_return_pct,
        sum.account.cash_balance,
        sum.realized_pnl_total
    );
    println!(
        "回撤: {:.2}% | 日内亏损: {:.2}% | 胜率: {:.1}% ({} 笔) | 熔断状态: {}",
        sum.drawdown_pct,
        sum.daily_loss_pct,
        sum.win_rate_pct,
        sum.total_trades,
        if sum.account.circuit_breaker_tripped {
            sum.account
                .breaker_reason
                .as_deref()
                .unwrap_or("已熔断")
        } else {
            "正常"
        }
    );
    println!("当前持仓 ({}):", positions.len());
    for p in &positions {
        println!(
            "  {} {} qty={:.6} entry={:.4} lev={:.1}x liq={:.4} sl={:?} tp={:?}",
            p.symbol, p.side.label(), p.quantity, p.entry_price, p.leverage, p.liquidation_price, p.stop_loss, p.take_profit
        );
    }
    println!("最近哨兵信号 ({}):", signals.len());
    for s in &signals {
        println!(
            "  [{}] {} {} ({:.0}%) {} -> {}",
            s.symbol, s.action, s.ai_provider, s.confidence * 100.0, s.playbook, s.execution_status
        );
    }
    Ok(())
}

fn cmd_order(args: &[String]) -> Result<(), String> {
    let db_path = db_path_from_args(args);
    let paper = PaperEngine::open(&db_path)?;
    let risk_cfg = paper.load_risk_config();

    let symbol = arg_value(args, "--symbol").unwrap_or_else(|| "BTC".into());
    let exchange = arg_value(args, "--exchange")
        .and_then(|s| ExchangeKind::parse(&s))
        .unwrap_or(ExchangeKind::Binance);
    let side = arg_value(args, "--side")
        .and_then(|s| PositionSide::parse(&s))
        .unwrap_or(PositionSide::Long);
    let qty = arg_value(args, "--qty").and_then(|s| s.parse::<f64>().ok());
    let limit_price = arg_value(args, "--limit").and_then(|s| s.parse::<f64>().ok());
    let stop_loss = arg_value(args, "--sl").and_then(|s| s.parse::<f64>().ok());
    let take_profit = arg_value(args, "--tp").and_then(|s| s.parse::<f64>().ok());
    let leverage = arg_value(args, "--leverage")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(2.0);
    let mark = match arg_value(args, "--price").and_then(|s| s.parse::<f64>().ok()) {
        Some(p) => p,
        None => {
            let client = ExchangeClient::new(arg_value(args, "--proxy").as_deref());
            let (_, bars) =
                client.fetch_klines_with_fallback(exchange, &symbol, KlineInterval::M5, 10)?;
            bars.last()
                .map(|c| c.close)
                .ok_or_else(|| "无法获取最新市价".to_owned())?
        }
    };

    let req = PaperOrderRequest {
        symbol,
        exchange,
        position_side: side,
        order_type: if limit_price.is_some() {
            OrderType::Limit
        } else {
            OrderType::Market
        },
        quantity: qty,
        limit_price,
        stop_loss,
        take_profit,
        leverage,
        source: "cli".into(),
        note: "CLI 手工模拟单".into(),
    };
    let res = paper.submit_open_order(&req, mark, None, &risk_cfg)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&res).unwrap_or_default()
    );
    Ok(())
}

fn cmd_dry_run_sign(args: &[String]) -> Result<(), String> {
    let exchange = arg_value(args, "--exchange")
        .and_then(|s| ExchangeKind::parse(&s))
        .unwrap_or(ExchangeKind::Binance);
    let symbol = arg_value(args, "--symbol").unwrap_or_else(|| "BTC".into());
    let side = match arg_value(args, "--side")
        .unwrap_or_else(|| "buy".into())
        .to_ascii_lowercase()
        .as_str()
    {
        "sell" | "short" => OrderSide::Sell,
        _ => OrderSide::Buy,
    };
    let quantity = arg_value(args, "--qty")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.01);
    let price = arg_value(args, "--price").and_then(|s| s.parse::<f64>().ok());
    let creds = ExchangeCredentials::from_env(exchange).unwrap_or_else(|| {
        ExchangeCredentials::new(
            "DEMO_API_KEY_ONLY",
            "DEMO_API_SECRET_ONLY",
            (exchange == ExchangeKind::Okx).then(|| "DEMO_PASSPHRASE".into()),
        )
    });
    let req = OrderRequest {
        exchange,
        market_kind: virtual_diary::exchange::MarketKind::Spot,
        symbol,
        side,
        order_type: if price.is_some() {
            OrderType::Limit
        } else {
            OrderType::Market
        },
        quantity,
        price,
        time_in_force: TimeInForce::Gtc,
        reduce_only: false,
        margin_mode: virtual_diary::exchange::MarginMode::Isolated,
        leverage: None,
        client_order_id: Some(format!("vd-dry-{}", Utc::now().timestamp())),
    };
    let signed = build_signed_order_request(&req, &creds, Utc::now().timestamp_millis(), true)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&signed.redacted()).unwrap_or_default()
    );
    Ok(())
}

fn cmd_reset(args: &[String]) -> Result<(), String> {
    let db_path = db_path_from_args(args);
    let capital = arg_value(args, "--capital")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(10_000.0);
    let paper = PaperEngine::open(&db_path)?;
    paper.reset_account(capital)?;
    println!("模拟盘已重置：初始资金 ${capital:.2}（{}）", db_path.display());
    Ok(())
}
