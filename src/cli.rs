use rtmp_check::*;
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, IsTerminal},
};
pub fn main() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let code = runtime.block_on(run()).unwrap_or_else(|e| {
        eprintln!("{e}");
        2
    });
    std::process::exit(code)
}
async fn run() -> Result<i32, Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_default();
    if !matches!(command.as_str(), "rules" | "check" | "serve") {
        println!("rtmp-check check URL [--stream-key KEY] [--dry-run | --no-push | --test-url URL | --test-stream NAME | --allow-push-original] [--yes] [--input FILE] [--json PATH|-] [--config FILE] [--trace all|icmp|tcp|udp|off] [--mtr] [--trace-index N] [--resolver IP|https://...] [--rdns] [--online-geo | --mmdb FILE]\nrtmp-check rules list|reload|rollback [--rules FILE]\nrtmp-check serve");
        return Ok(2);
    }
    let mut data = json!({});
    let mut file = None;
    let mut rules_path = None;
    let mut action = String::new();
    let mut config = json!({});
    while let Some(a) = args.next() {
        match a.as_str() {
            "--rules" => rules_path = Some(args.next().ok_or("需要规则文件路径")?),
            "--json" => file = Some(args.next().ok_or("需要输出路径")?),
            "--config" => {
                config =
                    serde_json::from_str(&fs::read_to_string(args.next().ok_or("需要配置路径")?)?)?
            }
            "--fill-probe-result" => {
                let v: Value =
                    serde_json::from_str(&fs::read_to_string(args.next().ok_or("需要对照报告")?)?)?;
                let p = v.get("probe_result").unwrap_or(&v);
                if data["probes"].is_null() {
                    data["probes"] = json!({})
                }
                if !data["probes"]["target"].is_null() && data["probes"]["target"] != p["target"] {
                    return Err("对照目标不一致".into());
                }
                for (k, v) in p.as_object().ok_or("无效探针数据")? {
                    if !v.is_null() {
                        data["probes"][k] = v.clone()
                    }
                }
            }
            s if s.starts_with("--") => {
                let key = s[2..].replace('-', "_");
                data[&key] = match key.as_str() {
                    "mtr"
                    | "rdns"
                    | "online_geo"
                    | "yes"
                    | "dry_run"
                    | "no_push"
                    | "allow_push_original" => json!(true),
                    "trace_index" | "global_timeout" | "dns_timeout" | "tcp_timeout"
                    | "max_ips" | "handshake_timeout" | "push_duration" | "push_timeout"
                    | "clock_skew_seconds" | "max_log_bytes" | "max_width" | "max_height"
                    | "max_bitrate" => json!(args.next().ok_or("需要数值")?.parse::<u64>()?),
                    _ => json!(args.next().ok_or("缺少选项值")?),
                }
            }
            s if command == "rules" => action = s.into(),
            s if data["push_url"].is_null() => data["push_url"] = json!(s),
            _ => return Err("存在多余参数".into()),
        }
    }
    let path = rules_path.unwrap_or("rules.json".into());
    if command == "serve" {
        api::serve(path).await?;
        return Ok(0);
    }
    let active = format!("{path}.active");
    let previous = format!("{path}.previous");
    let load = |p: &str| {
        fs::read_to_string(p)
            .ok()
            .and_then(|s| media::Rules::parse(&s))
    };
    let current = load(&active)
        .or_else(|| load(&path))
        .unwrap_or_else(builtin);
    if command == "rules" {
        match action.as_str() {
            "list" => println!("{}", serde_json::to_string_pretty(&current.raw)?),
            "reload" | "rollback" => {
                let new = load(if action == "reload" { &path } else { &previous })
                    .ok_or("规则校验失败，保留现有版本")?;
                fs::write(&previous, current.raw.to_string())?;
                fs::write(&active, new.raw.to_string())?;
                println!("已启用 {}", new.version)
            }
            _ => return Err("未知规则命令".into()),
        }
        return Ok(0);
    }
    config
        .as_object_mut()
        .ok_or("配置格式错误")?
        .extend(data.as_object().unwrap().clone());
    config["yes"] = json!(data["yes"] == true);
    if config["trace"].is_null() {
        config["trace"] = json!("all");
    }
    if config["trace"] == "all" {
        for (key, default) in [
            ("trace_index", json!(0)),
            ("mtr", json!(true)),
            ("rdns", json!(true)),
        ] {
            if config[key].is_null() {
                config[key] = default;
            }
        }
    }
    let mut o: Options = serde_json::from_value(config).map_err(|_| "配置或参数错误")?;
    if o.mtr && o.trace.is_empty() {
        o.trace = "icmp".into()
    }
    if o.trace == "off" {
        o.trace.clear();
    }
    if !matches!(o.trace.as_str(), "" | "all" | "tcp" | "udp" | "icmp")
        || o.mmdb.is_some() && o.online_geo
    {
        return Err("追踪参数无效".into());
    }
    if o.mode == "server" {
        o.mode = "server_agent".into()
    }
    if !matches!(
        o.mode.as_str(),
        "client" | "server_agent" | "subnet_probe" | "public_probe"
    ) {
        return Err("角色无效".into());
    }
    if o.wants_push() && !o.yes {
        if !io::stdin().is_terminal() {
            return Err("非交互推流需要 --yes".into());
        }
        eprintln!("将真实推流，可能触发录制、计费与业务告警。输入 YES 确认");
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        o.yes = line.trim() == "YES";
    }
    logbook::begin_check();
    let r = diagnose(o, &current).await;
    if let Some(p) = file {
        let s = serde_json::to_string_pretty(&r)?;
        if p == "-" {
            println!("{s}")
        } else {
            fs::write(p, s)?
        }
    } else {
        println!(
            "{}  {}  {}  置信度 {}\n",
            r["overall"], r["failed_stage"], r["failure_code"], r["confidence"]
        );
        for e in r["checks"].as_array().unwrap() {
            println!("{} {} {}", e["stage"], e["status"], e["detail"])
        }
        for e in r["evidence"].as_array().unwrap() {
            if e["type"] == "route" {
                println!(
                    "{} {} {}  {}",
                    e["engine"], e["protocol"], e["target"], e["detail"]
                );
                println!("TTL  地址  丢包%  收/发  平均(ms)  最快  最慢  标准差");
                for h in e["hops"].as_array().unwrap() {
                    let num = |k: &str| {
                        h[k].as_f64()
                            .map(|v| format!("{v:.1}"))
                            .unwrap_or("—".into())
                    };
                    println!(
                        "{} {} {} {}/{} {} {} {} {} {}",
                        h["ttl"],
                        h["addresses"],
                        num("loss_pct"),
                        h["received"],
                        h["sent"],
                        num("avg_ms"),
                        num("min_ms"),
                        num("max_ms"),
                        num("stddev_ms"),
                        h["nodes"]
                    );
                }
            } else {
                println!("{e}")
            }
        }
        println!(
            "告警 {}\n{}\n{}",
            r["warning_codes"], r["suggestion"], r["side_effects_notice"]
        );
    }
    Ok(if r["overall"].as_str().unwrap().starts_with("PASS") {
        0
    } else {
        1
    })
}
