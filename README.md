# RTMP Check

Tauri 2 中文桌面诊断工具。桌面、命令行和受限 HTTP 服务共享 Rust 引擎。面向自有或已授权的推流入口。

## 运行

从 [Releases](https://github.com/qiphon/rtmp-check/releases) 下载 Windows 或 Linux 压缩包。每个平台只有一个程序，双击启动桌面，带 check、rules 或 serve 参数使用命令行。旧脚本需将命令名改为 rtmp-check。Windows 和 Linux x86_64 发布版均内置 FFmpeg 与 ffprobe，无需单独安装、配置 PATH 或在首次推流时下载。

### 内置 FFmpeg

仅检查链路时不会启动 FFmpeg。确认真实推流后，程序按需将 FFmpeg 解压到独立的临时目录，核对 SHA-256 后启动。提供本地媒体文件时，ffprobe 同样按需解压。正常结束后自动清理。临时目录需要写入和执行权限。若仍出现 `FFMPEG_NOT_FOUND` 或 `FFPROBE_NOT_FOUND`，请检查错误日志中的 `MEDIA_EXTRACT_FAILED`、`MEDIA_SPAWN_FAILED` 和安全软件记录。

内置版支持 RTMP、RTMPS 推流和 MP4、FLV、MKV、TS 等常见媒体的检查。CLI 可通过 `--ffmpeg-path` 和 `--ffprobe-path` 指定自己的完整可执行文件路径。命令行自定义工具需为 4.0 或更高版本并具备对应能力。

发布版使用 [FFmpeg 8.1.4](https://github.com/FFmpeg/FFmpeg/tree/b591b1fc0f69af869a2462963b96ef8aeeb456b6) 与 [x264](https://github.com/mirror/x264/tree/c24e06c2e184345ceb33eb20a15d1024d9fd3497) 构建的独立命令行程序（GPLv3 或更高版本）。同一 Release 中的 `media-sources.tar.gz` 提供对应源码、许可证和构建脚本，使用软件无需额外下载该文件。

### 桌面自动升级

使用 `v1.1.0-preview.11` 或更早版本时，需要先从 [Releases](https://github.com/qiphon/rtmp-check/releases) 手动下载一次带有「检查更新」的版本，解压到可写目录。Windows 和 Linux x86_64 桌面版每次启动会检查一次更新，也可以点击右上角「检查更新」。检查只访问 GitHub，不上传推流地址、推流码或诊断报告。命令行、服务端模式和本地开发构建不自动检查。

按 GitHub Actions 运行 ID 比较版本，接收 main 的预览版及版本标签发布的包。发现新版可选择「稍后」。请先导出需要保留的报告，再点击「下载并升级」。程序会显示下载进度，优先使用四路分片，失败后改为单连接下载完整压缩包。发布流程生成 `updates.json`，客户端通过 HTTPS 获取清单，核对压缩包和程序的大小及 SHA-256。校验依赖 GitHub 发布源，没有独立的代码签名。

校验通过后在原位置替换程序并自动重启。若 30 秒内未收到新版界面的启动确认，旧进程会尝试恢复原文件。上一个版本保存在程序旁的 `.rtmp-check.rollback/previous`（Windows 为 `.rtmp-check.exe.rollback/previous`）。如需手动恢复，请关闭程序，将备份复制回原目录并改回原程序名。

### 检查中断排查

展开报告下方的「查看错误日志」，可刷新并查看最近 64 KiB。Windows 日志在 `%LOCALAPPDATA%\rtmp-check\logs\diagnostic.log`，Linux 默认在 `~/.local/state/rtmp-check/logs/diagnostic.log`，支持 XDG_STATE_HOME。约 1 MiB 轮换一次，保留上一份。仅记录时间、版本、进程号、阶段、状态码和异常位置等，不记录输入地址、文件路径或原始错误内容。

桌面检查使用同一可执行文件的独立子进程，参数通过标准输入传递。CHECK_STARTED 的 value 对应子进程 PID，可用来定位其各阶段记录。WORKER_EXIT 的 value 是退出码，Linux 信号另记 WORKER_SIGNAL。诊断的 40 秒总超时之外，桌面还设有 45 秒子进程等待上限。

源码编译用最新稳定版 Rust。Linux 桌面需要 WebKitGTK 4.1、GTK3 和相关开发包，Windows 需要 MSVC 和 WebView2。构建命令见 [.github/workflows/build.yml](.github/workflows/build.yml)。

```sh
cargo run --locked --features custom-protocol --bin rtmp-check
cargo build --locked --release --features custom-protocol --bin rtmp-check
cargo test --locked
cargo build --locked --bin rtmp-check
python3 tests/loopback.py
```

上述本地开发命令使用系统媒体工具。复现发布版时，在 Ubuntu 24.04 安装 `build-essential nasm pkg-config libssl-dev`，执行 `bash .github/scripts/build-media.sh linux`。Windows 目标另装 `gcc-mingw-w64-x86-64`，将脚本参数换为 `windows` 并将生成的 `media-bin` 目录复制到 Windows 仓库根目录。在目标系统使用 `cargo build --locked --release --features custom-protocol,embedded-media --bin rtmp-check` 构建，再运行 `python tests/loopback.py --embedded` 验证。

桌面默认只执行 A 地址预检、B DNS 与 TCP、C 协议握手。填入本地文件绝对路径后额外运行 E。选择独立测试流会切换整条诊断链路至该签名地址。原流模式需确认，最多推送 3 秒。导出按钮写入系统下载目录。

## 用 OBS 的配置验证推流

「链路通过 · 未执行推流」（`PUSH_NOT_EXECUTED`）表示地址预检、TCP 和握手已通过，但没有发送发布请求。单击「检查链路」或在默认模式下按 Enter 只检查链路，即使填写了推流码也不会发布。此时 JSON 保留 `INCONCLUSIVE`，不能据此判断推流码是否有效。

1. 将 OBS 的「服务器」和「推流码」分别填入两栏。验证推流使用内置的 H.264 和 AAC 测试信号。
2. 若 OBS 正在直播，请使用独立的已签名测试流。验证同一推流码前先停止 OBS，以免发生流名冲突或抢占直播。
3. 点击「验证推流 · 3 秒」并确认。工具会重新检查链路，再推送测试画面和声音。请看 D 阶段结果。取消确认不会发布，快捷按钮也不会改变默认模式。

分栏输入参考 [OBS 的 RTMP 输出](https://github.com/obsproject/obs-studio/blob/8057a2e642bd3700d3ace9dce987e12d3c99b0b8/plugins/obs-outputs/rtmp-stream.c#L1179-L1223) 和 [推流码解析](https://github.com/obsproject/obs-studio/blob/8057a2e642bd3700d3ace9dce987e12d3c99b0b8/plugins/obs-outputs/librtmp/parseurl.c#L252-L278)。服务器路径及其参数用于连接的 `app`、`tcUrl`，推流码及其参数用于发布的 `playpath`。推流码中的百分号编码解码一次，原有加号保留。完整 URL 单栏输入仍原样交给 FFmpeg。工具不会读取 OBS 配置，测试结果只代表本次 FFmpeg 推流。

## 推流地址与推流码

两个输入框均明文显示。只填域名（如 push.example.org）默认使用 RTMP 1935，RTMPS 请带 rtmps://（默认 443）。仅检查链路可以省略推流码，不会发布。若需要推流，可填写完整地址并留空推流码，或拆分填写。

| 推流地址 | 推流码 | 拼接结果 |
| --- | --- | --- |
| push.example.org | room | rtmp://push.example.org/live/room |
| rtmps://push.example.org/show | room?sign=xxx | rtmps://push.example.org/show/room?sign=xxx |
| push.example.org:1936 | app/room | rtmp://push.example.org:1936/app/room |

拆分输入的推流码在报告中隐藏。不要把明文输入框截图发给他人。CLI 支持 `--stream-key`，如需避免凭据出现在命令行历史中，可改用本地受限配置中的 stream_key 字段。

## 命令行

```sh
rtmp-check check --dry-run --json out.json "$PUSH_URL"
rtmp-check check --no-push --input ./source.mp4 --input-type file "$PUSH_URL"
rtmp-check check --test-url "$SIGNED_TEST_URL" "$PUSH_URL"
rtmp-check check --allow-push-original "$PUSH_URL"
rtmp-check rules list
rtmp-check rules reload --rules rules.json
rtmp-check rules rollback --rules rules.json
```

默认不改流名、不发布。--test-stream 仅替换末段，调用方需保证签名匹配。非交互发布必须额外指定 --yes。测试信号为 640×360、25 fps、H.264 和 AAC，业务输入文件只用于本地检查。真实推流可能触发录制、计费、转码、状态变化和告警，测试流由服务端按既定策略回收。FFmpeg 无法完全复现业务 SDK。签名可能在本机进程参数中可见，使用短期独立测试凭据。报告隐藏查询串，保留流名和 IP，分享前检查路径是否含密钥。

--json - 输出 JSON 至标准输出。退出码 0 表示 PASS 或 PASS_WITH_WARNINGS，1 表示 FAIL 或 INCONCLUSIVE，2 指工具或参数错误。未执行发布且前序无致命错误时返回 INCONCLUSIVE。故障码、建议与排序见 [codes.json](codes.json)。为防止签名外泄，仅保留日志中的数值进度、退出码和规则结果。

--config 接受 JSON 对象，字段见 [Options](src/lib.rs)。同名命令行参数把下划线替换成短横线。例如 --global-timeout 40、--dns-timeout 2、--max-ips 4。max_width、max_height、max_bitrate 默认不限，单位分别为像素、像素、每流 bit/s。auth_profile 可用 auto、tencent 或指定所需参数名。tx_time_format 支持 auto、hex、decimal、iso8601。依据本机时钟预检，默认容忍 300 秒。强制 TLS 证书验证。规则重新加载会校验正则和优先级，服务每两秒检查变更，优先读取 .active 文件，校验失败保留内存版本。桌面使用编译时内置规则。

## 对照诊断

```sh
rtmp-check check --mode server --lan-ip "$LAN_IP" --dry-run --json server.json "$PUSH_URL"
rtmp-check check --mode subnet_probe --dry-run --json subnet.json "$PUSH_URL"
rtmp-check check --mode public_probe --dry-run --json public.json "$PUSH_URL"
rtmp-check check --fill-probe-result server.json --fill-probe-result subnet.json --fill-probe-result public.json "$PUSH_URL"
```

在各自机器分别运行前三条。仅回填同一目标、同一故障时段的可信报告，工具匹配主机和端口，不验证文件来源。可参考报告中的 commands、probe_template 手动填入监听状态 none、loopback 或 bound 及各视角 TCP 状态。客户端单点拒绝连接仅报告 CLOSED_UNVERIFIED。阶段 F 需 server 模式配置 server_api_url 和环境变量 RTMP_SERVER_TOKEN。接口使用 HTTPS GET、Bearer 鉴权及 stream 参数，预期 JSON 含布尔 active、整数 concurrency、整数 reject_code，响应带 Content-Length，最多 64 KiB。

## 受限 HTTP 服务与自动探针

设置 RTMP_TOKEN（至少 32 字符）、RTMP_HOST 和 RTMP_IPV4（单个授权公网 IPv4）后执行 rtmp-check serve。仅绑定 127.0.0.1:8787。远程使用需由管理员配置 HTTPS 反向代理并限制访问。接口见 [openapi.yaml](openapi.yaml)。仅允许 1935、443，DNS 全部结果必须匹配固定地址。远程调用只开放 dry-run，不允许读取本地文件或启动 FFmpeg。任务、幂等键和配额在内存中，重启清空。RTMP_TTL 单位秒，默认保留 24 小时。审计输出至标准错误。

部署探针时额外设置 RTMP_ROLE 为 subnet_probe、public_probe 或 server_agent。服务端还需 RTMP_LAN_IP。调用端 --config 中配置以下字段，并分别设置 RTMP_SUBNET_PROBE_TOKEN、RTMP_PUBLIC_PROBE_TOKEN、RTMP_SERVER_AGENT_TOKEN。只向节点发送目标主机、端口、协议和占位路径。节点需信任且具备对应网络视角。

```json
{"probe_node":{"subnet_probe":"https://subnet.example.org","public_probe":"https://public.example.org","server_agent":"https://agent.example.org"}}
```

不具备固定公网地址的内网入口可使用手动 JSON 回填。网络对照结果是排查依据，仍需结合防火墙、负载均衡和服务日志确认实际拦截点。

## 路由追踪与 MTR

参考 [OpenTrace](https://github.com/Archeb/opentrace) 的工作方式，在 Rust 中独立实现适配器，调用外部 [NextTrace](https://github.com/nxtrace/NTrace-core/releases) 的 MTR RAW 接口。仓库和构建产物不包含这两个项目的源码或二进制。

1. 将 NextTrace 完整版放入 PATH，CLI 也可以用 --nexttrace-path 指定可信程序的绝对路径。按对应系统文档配置探测权限，Windows 使用 TCP 或 UDP 需要 Npcap。
2. 在桌面「网络检测」选择 ICMP、TCP 或 UDP，或使用以下命令。TCP 和 UDP 使用推流地址的端口。默认不启动追踪，不会通过 HTTP API 开放该功能。
3. 勾选 MTR 后每跳最多采样 5 次，关闭 MTR 时使用单轮采样。最多 30 跳，追踪 13 秒后停止并保留已收到的结果。界面和 JSON 显示各跳响应地址、收发数、未应答比例、往返耗时及标准差。负载均衡时统计按跳数合并，保留全部响应地址。中间节点限速或不回包不代表实际转发丢包。

```sh
rtmp-check check --dry-run --trace tcp --mtr "$PUSH_URL"
rtmp-check check --dry-run --trace icmp --trace-index 2 --rdns "$PUSH_URL"
rtmp-check check --dry-run --trace udp --mmdb ./ipinfoLocal.mmdb "$PUSH_URL"
rtmp-check check --no-push --resolver https://dns.example.org/dns-query "$PUSH_URL"
```

自定义解析器可填 DNS IP（UDP 53）或 HTTPS DoH 地址（RFC 8484 POST）。查询 A 和 AAAA，按结果去重。--trace-index 从 1 开始，选择 DNS 列表中的一个节点；普通 TCP 和握手仍按 max_ips 并行检测。FFmpeg 独立使用系统解析。自定义 DNS 会向所选服务器发送域名。NextTrace 接收数值 IP，不接收推流 URL。默认禁用反向解析和在线归属查询。--rdns 查询 PTR，--online-geo 会向外部服务发送节点 IP，也可用 --mmdb 选择本地 IPInfo 数据库。

NextTrace 缺失或无有效输出时，Linux 尝试系统 traceroute，Windows 仅 ICMP 可降级为 tracert（固定每跳 3 次，低于 1 ms 以 0.5 ms 估算）。系统工具不提供归属信息或周期性 MTR，降级时使用一次多样本探测。工具不可用或部分超时将标记在 evidence 的 route 项，不改变 RTMP 结论。
