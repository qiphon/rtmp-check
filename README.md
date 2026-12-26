# RTMP Check

Tauri 2 中文桌面诊断工具。桌面、命令行和受限 HTTP 服务共享 Rust 引擎。面向自有或已授权的推流入口。

## 运行

从 [Releases](https://github.com/qiphon/rtmp-check/releases) 下载 Windows 或 Linux 压缩包。每个平台只有一个程序，双击启动桌面，带 check、rules 或 serve 参数使用命令行。旧脚本需将命令名改为 rtmp-check。Windows 和 Linux x86_64 发布版均内置 FFmpeg 与 ffprobe，无需单独安装、配置 PATH 或在首次推流时下载。

### HTTP 批量诊断

1. 在浏览器开发者工具的「网络」中筛选需要排查的请求，选择「复制全部为 cURL（bash）」。切换到「HTTP 批量诊断」，将多条命令粘贴到同一个输入框。
2. 确认预览中的方法、接口和目标域名。默认并发上限为 6，可调至 2–16。默认自动协商协议，也可选择仅 HTTP/1.1 后重新对比。
3. 点击「开始对比」并确认发送。工具先按原顺序逐条请求，再用独立连接池并发执行。正常情况下每条请求会发出两次。逐条轮未发送的请求、超时的写入请求在并发轮跳过。超时的在途请求保留实际耗时和已收到的响应头信息，未发送的请求不计入耗时。只测试有权访问且可安全重复执行的接口。默认跳过带请求体、覆盖请求方法及 GET、HEAD、OPTIONS 以外的请求。勾选写入选项可能产生真实且重复的业务操作。停止无法撤销已送达的请求。
4. 按序号对照状态码、实际协议、收到响应头的时间、总耗时和并发时间线。HTTP 429 可能与限流有关，若返回数字形式的 Retry-After，界面会显示建议等待秒数。登录失效、请求先后关系和前一轮累计用量也会影响结果。工具不执行浏览器跨域检查、不共享浏览器缓存、不自动刷新凭据，不解析响应中的业务错误码。
5. 可导出脱敏 JSON，保留请求序号、方法、目标来源、两轮测量和结论，省略路径、查询参数、请求头与正文。原始 cURL 可能包含登录凭据，仅在本机解析，确认后向对应目标发送。使用后点击「清空」。

每批最多 100 条、输入最多 1 MiB，支持多行续写、分号分隔、常用请求头、Cookie 与单个内联请求体。不会运行 shell、读取文件、自动重试或跟随重定向。遇到不支持的参数会停止整批解析。每次请求最多 12 秒，每轮最多 90 秒，每个响应最多读取 8 MiB。HTTP 检查仅在桌面端提供。

### 内置 FFmpeg

仅检查链路时不会启动 FFmpeg。确认真实推流后，程序按需将 FFmpeg 解压到独立的临时目录，核对 SHA-256 后启动。提供本地媒体文件时，ffprobe 同样按需解压。正常结束后自动清理。临时目录需要写入和执行权限。若仍出现 `FFMPEG_NOT_FOUND` 或 `FFPROBE_NOT_FOUND`，请检查错误日志中的 `MEDIA_EXTRACT_FAILED`、`MEDIA_SPAWN_FAILED` 和安全软件记录。

Rust 引擎负责 RTMP、RTMPS 握手、鉴权、发布和接收服务端响应。FFmpeg 只生成音视频，命令行不含推流地址、推流码或发布密码。ffprobe 支持 MP4、FLV、MKV、TS 等常见媒体的检查。CLI 可通过 `--ffmpeg-path` 和 `--ffprobe-path` 指定可信的完整可执行文件路径。自定义工具需为 4.0 或更高版本并具备对应能力，动态测试需要 libx264、AAC、lavfi、testsrc2 和 sine。

发布版使用 [FFmpeg 8.1.4](https://github.com/FFmpeg/FFmpeg/tree/b591b1fc0f69af869a2462963b96ef8aeeb456b6) 与 [x264](https://github.com/mirror/x264/tree/c24e06c2e184345ceb33eb20a15d1024d9fd3497) 构建的独立命令行程序（GPLv3 或更高版本）。同一 Release 中的 `media-sources.tar.gz` 提供对应源码、许可证和构建脚本，使用软件无需额外下载该文件。

### 桌面自动升级

使用 `v1.1.0-preview.11` 或更早版本时，需要先从 [Releases](https://github.com/qiphon/rtmp-check/releases) 手动下载一次带有「检查更新」的版本，解压到可写目录。Windows 和 Linux x86_64 桌面版每次启动会检查一次更新，也可以点击右上角「检查更新」。检查只访问 GitHub，不上传推流地址、推流码或诊断报告。命令行、服务端模式和本地开发构建不自动检查。

按 GitHub Actions 运行 ID 比较版本，接收 main 的预览版及版本标签发布的包。发现新版可选择「稍后」。请先导出需要保留的报告，再点击「下载并升级」。程序会显示下载进度，优先使用四路分片，失败后改为单连接下载完整压缩包。发布流程生成 `updates.json`，客户端通过 HTTPS 获取清单，核对压缩包和程序的大小及 SHA-256。校验依赖 GitHub 发布源，没有独立的代码签名。

校验通过后在原位置替换程序并自动重启。若 30 秒内未收到新版界面的启动确认，旧进程会尝试恢复原文件。上一个版本保存在程序旁的 `.rtmp-check.rollback/previous`（Windows 为 `.rtmp-check.exe.rollback/previous`）。如需手动恢复，请关闭程序，将备份复制回原目录并改回原程序名。

### 检查中断排查

展开报告下方的「查看错误日志」，可刷新并查看最近 64 KiB。Windows 日志在 `%LOCALAPPDATA%\rtmp-check\logs\diagnostic.log`，Linux 默认在 `~/.local/state/rtmp-check/logs/diagnostic.log`，支持 XDG_STATE_HOME。桌面端和命令行每次开始检查时会清除上次的诊断日志和轮换备份，只保留本次记录。取消确认不会清除日志，已导出的报告不受影响。单次检查日志达到约 1 MiB 时轮换一次。仅记录时间、版本、进程号、阶段、状态码和异常位置等，不记录输入地址、文件路径或原始错误内容。

桌面检查使用同一可执行文件的独立子进程，参数通过标准输入传递。点击停止或关闭窗口会取消诊断并断开试推。CHECK_STARTED 的 value 对应子进程 PID，可用来定位各阶段记录。WORKER_EXIT 的 value 是退出码，Linux 信号另记 WORKER_SIGNAL。桌面诊断总超时默认 40 秒，子进程等待上限 45 秒。稳定性测试会给这两个上限分别加上所选的推流时长。

源码编译用最新稳定版 Rust。Linux 桌面需要 WebKitGTK 4.1、GTK3 和相关开发包，Windows 需要 MSVC 和 WebView2。构建命令见 [.github/workflows/build.yml](.github/workflows/build.yml)。

```sh
cargo run --locked --features custom-protocol --bin rtmp-check
cargo build --locked --release --features custom-protocol --bin rtmp-check
cargo test --locked
cargo build --locked --bin rtmp-check
python3 tests/loopback.py
python3 tests/publish.py
python3 tests/certificate.py
python3 tests/route.py
```

上述本地开发命令使用系统媒体工具。复现发布版时，在 Ubuntu 24.04 安装 `build-essential nasm pkg-config libssl-dev`，执行 `bash .github/scripts/build-media.sh linux`。Windows 目标另装 `gcc-mingw-w64-x86-64`，将脚本参数换为 `windows` 并将生成的 `media-bin` 目录复制到 Windows 仓库根目录。在目标系统使用 `cargo build --locked --release --features custom-protocol,embedded-media --bin rtmp-check` 构建，再运行 `python tests/loopback.py --embedded` 验证。

## 一键检测与试推

桌面默认选择「自动检测」。填入域名或服务器地址后点击「一键检测」，即可执行地址预检、DNS、多地址网络检测和握手。提供本地文件后还会校验业务媒体。可在报告中查看每个地址和协议的结果，或导出 JSON 到下载目录。

1. 填入 OBS 的服务器地址和推流码，或粘贴完整推流 URL。主按钮自动变为「检测并试推」，按 Enter 效果相同。
2. 若 OBS 正在直播，请提供独立的已签名测试流。验证原流前先停止使用同一推流码的 OBS，以免发生流名冲突或抢占直播。
3. 确认后，工具向所选目标推送 640×360、25 fps 的 H.264 静态图和 44.1 kHz 单声道静音 AAC。原流最多 3 秒，独立测试流默认 8 秒。选择「仅测链路」只检测网络和握手，取消则不开始本次诊断。
4. D 阶段要求收到服务端的 `NetStream.Publish.Start`，并核对编码器退出码、进度结束标志、帧数、时长和实际发送的音视频。报告列出发送端码率、写入耗时、重连和跳过的帧。收到 `NetStream.Publish.BadName` 表示服务端拒绝了流名，具体原因仍需核对平台日志。

### 独立流稳定性测试

提供原推流地址和推流码（或完整原流 URL）以及平台分配的独立测试流完整 URL。选择「稳定性测试」，确认后发送动态测试图和 48 kHz 双声道静音 AAC。支持 720p、1080p，30 或 60 fps，H.264 CBR 目标码率 500–12000 kbps，关键帧间隔 2 秒，时长 5–60 秒。默认 720p、30 fps、3000 kbps、15 秒。

可选断线重连一次。仅在发送期间连接中断后重试，从关键帧恢复并重发音视频头。服务端明确拒绝发布时不会自动重推。重连、跳帧或单次发送超过 1 秒会触发 `PUBLISH_UNSTABLE`。稳定性测试的平均发送码率低于目标的 80% 会触发 `BITRATE_LOW`。该值按音视频载荷字节和实际发送时间估算，包含编码器启动时间，受本机 CPU 影响。请结合平台收流状态核实。

工具不会读取 OBS 配置。测试信号无法覆盖真实场景的采集、编码器负载、长期网络变化、录制、转码和观众播放。业务输入文件只用于本地检查。

缺少推流码和完整路径，或仅选择链路检测时，握手成功会显示「链路通过 · 未执行推流」（`PUSH_NOT_EXECUTED`）。此时 JSON 保留 `INCONCLUSIVE`，不能判断推流码是否有效。测试图片可用带 librsvg 的 FFmpeg 重新生成。

```sh
ffmpeg -loop 1 -framerate 25 -i assets/test-card.svg -t 1 -an -c:v libx264 -profile:v baseline -pix_fmt yuv420p -g 25 -crf 17 -movflags +faststart -y assets/test-card.mp4
```

发布流程参考 [OBS Studio 33.0.3 的 RTMP 输出](https://github.com/obsproject/obs-studio/blob/33.0.3/plugins/obs-outputs/rtmp-stream.c#L1179-L1229) 和 [推流码解析](https://github.com/obsproject/obs-studio/blob/33.0.3/plugins/obs-outputs/librtmp/parseurl.c#L126-L278)。分栏填写时，服务器路径及参数用于 `app` 和 `tcUrl`，推流码及参数用于 `playpath`。推流码按 OBS 规则处理 .flv 等后缀，百分号解码一次，保留字面加号和前导斜杠。完整 URL 取路径末段和查询串作为推流码，套用相同解析规则。推流码含斜杠或服务器有单独的签名参数时，优先分栏填写。

## 推流地址与推流码

只填域名（如 push.example.org）默认使用 RTMP 1935，拆分填入单段推流码时默认应用为 live。显式填写 `rtmp://push.example.org` 且没有路径时，应用名为空。RTMPS 请带 rtmps://（默认 443）。仅检查链路可以省略推流码，不会发布。

| 推流地址 | 推流码 | 拼接结果 |
| --- | --- | --- |
| push.example.org | room | rtmp://push.example.org/live/room |
| rtmps://push.example.org/show | room?sign=xxx | rtmps://push.example.org/show/room?sign=xxx |
| push.example.org:1936 | app/room | rtmp://push.example.org:1936/app/room |

报告和诊断日志隐藏应用路径、流名、签名和鉴权凭据。报告仍含主机和 IP，分享前请检查。不要分享输入框截图。CLI 支持 `--stream-key`，命令行参数可能出现在进程列表或历史记录中。可在限制读取权限的本地 `--config` JSON 文件中指定 `push_url`、`stream_key` 和可选的 `test_url`。

若服务端要求 Adobe 或 LLNW 发布鉴权，在桌面填写目标对应的账号和密码，或在同一配置文件填写 `username` 和 `password`。CLI 不接受 `--password`。请为不同目标分别管理配置，优先使用 RTMPS，明文 RTMP 无法保护签名和认证交换。

## 命令行

```sh
rtmp-check check --dry-run --json out.json "$PUSH_URL"
rtmp-check check --no-push --input ./source.mp4 --input-type file "$PUSH_URL"
rtmp-check check --test-url "$SIGNED_TEST_URL" "$PUSH_URL"
rtmp-check check --test-url "$SIGNED_TEST_URL" --stability --push-duration 15 --width 1280 --height 720 --fps 30 --bitrate-kbps 3000 --reconnect "$PUSH_URL"
rtmp-check check --allow-push-original "$PUSH_URL"
rtmp-check rules list
rtmp-check rules reload --rules rules.json
rtmp-check rules rollback --rules rules.json
```

CLI 默认不改流名、不发布。非交互发布必须额外指定 `--yes`。使用 `--test-stream` 只替换末段，沿用原查询串，请确保签名有效。独立测试会比较实际应用和流名，忽略签名并拦截常见别名。不同地址仍有可能被平台映射至同一直播间，请向平台确认测试流独立。缺少原流信息时无法核对别名，不能启动稳定性测试。真实发布可能触发录制、计费、转码、状态变化和告警，测试流由服务端按既定策略回收。

--json - 输出 JSON 至标准输出。退出码 0 表示 PASS 或 PASS_WITH_WARNINGS，1 表示 FAIL 或 INCONCLUSIVE，2 指工具或参数错误。未执行发布且前序无致命错误时返回 INCONCLUSIVE。故障码、建议与排序见 [codes.json](codes.json)。为防止签名外泄，仅保留日志中的数值进度、退出码和规则结果。

--config 接受 JSON 对象，字段见 [Options](src/lib.rs)。同名命令行参数把下划线替换成短横线。例如 --global-timeout 40、--dns-timeout 2、--max-ips 4。max_width、max_height、max_bitrate 默认不限，单位分别为像素、像素、每流 bit/s。auth_profile 可用 auto、tencent 或指定所需参数名。tx_time_format 支持 auto、hex、decimal、iso8601。依据本机时钟预检，默认容忍 300 秒。强制 TLS 证书验证。规则重新加载会校验正则和优先级，服务每两秒检查变更，优先读取 .active 文件，校验失败保留内存版本。桌面使用编译时内置规则。

## 对照诊断

```sh
rtmp-check check --mode server --lan-ip "$LAN_IP" --dry-run --json server.json "$PUSH_URL"
rtmp-check check --mode subnet_probe --dry-run --json subnet.json "$PUSH_URL"
rtmp-check check --mode public_probe --dry-run --json public.json "$PUSH_URL"
rtmp-check check --fill-probe-result server.json --fill-probe-result subnet.json --fill-probe-result public.json "$PUSH_URL"
```

在各自机器分别运行前三条。仅回填同一目标、同一故障时段的可信报告，工具匹配主机和端口，不验证文件来源。可参考报告中的 commands、probe_template 手动填入监听状态 none、loopback 或 bound 及各视角 TCP 状态。客户端单点拒绝连接仅报告 CLOSED_UNVERIFIED。

阶段 F 需 `--mode server`、配置 `server_api_url` 和环境变量 `RTMP_SERVER_TOKEN`。接口使用 HTTPS GET、Bearer 鉴权及 stream 参数，预期 JSON 含布尔 active、整数 concurrency、整数 reject_code，响应带 Content-Length，最多 64 KiB。真实试推在首帧发出后、推流结束前取样。若 `active=false`，报告 `SERVER_INACTIVE` 并提示核对接口延迟。未取得有效样本会提示 `SERVER_DIAG_UNAVAILABLE`。`--no-push` 可单独查询状态，不能据此判断本次开播成功。`--dry-run` 跳过这项查询。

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
2. 桌面和 CLI 默认对所有选中地址（默认最多 4 个）并行执行 ICMP、TCP、UDP 路由检测，开启 MTR 与反向 DNS。TCP 和 UDP 使用推流端口。可在「网络设置」选择单一协议或关闭追踪。HTTP API 不启动路由检测。
3. 全协议模式额外对照另一种协议的标准端口（RTMP 1935 或 RTMPS 443），原端口与对照端口相同时跳过对照。仅检查连接和握手，不向对照端口传递推流码或发布媒体，失败不会触发降级推流。
4. 勾选 MTR 后每跳最多采样 5 次，关闭 MTR 时使用单轮采样。最多 30 跳，追踪 13 秒后停止并保留已收到的结果。界面和 JSON 显示各跳响应地址、收发数、未应答比例、往返耗时及标准差。负载均衡时统计按跳数合并，保留全部响应地址。中间节点限速或不回包不代表实际转发丢包。

```sh
rtmp-check check --dry-run --trace all "$PUSH_URL"
rtmp-check check --dry-run --trace off "$PUSH_URL"
rtmp-check check --dry-run --trace tcp --mtr "$PUSH_URL"
rtmp-check check --dry-run --trace icmp --trace-index 2 --rdns "$PUSH_URL"
rtmp-check check --dry-run --trace udp --mmdb ./ipinfoLocal.mmdb "$PUSH_URL"
rtmp-check check --no-push --resolver https://dns.example.org/dns-query "$PUSH_URL"
```

自定义解析器可填 DNS IP（UDP 53）或 HTTPS DoH 地址（RFC 8484 POST）。查询 A 和 AAAA，按结果去重。--trace-index 0 追踪全部已选地址，指定单个节点时从 1 开始编号。指定单协议时 CLI 默认取第一个节点。普通 TCP 和握手仍按 max_ips 并行检测。发布、鉴权重试和断线重连固定使用本次通过握手的节点，RTMPS 继续用原主机名验证证书。可用 `--bind-ip` 指定本机源 IP，用 `--ip-family auto|ipv4|ipv6` 限制地址族。追踪节点序号只影响路由检测。自定义 DNS 会向所选服务器发送域名。NextTrace 接收数值 IP，不接收推流 URL。全协议模式默认使用 NextTrace 查询 PTR，可在界面关闭或在 CLI 配置中设置 `rdns: false`。默认禁用在线归属查询。--online-geo 会向外部服务发送节点 IP，也可用 --mmdb 选择本地 IPInfo 数据库。

NextTrace 缺失或无有效输出时，Linux 尝试系统 traceroute，Windows 仅 ICMP 可降级为 tracert（固定每跳 3 次，低于 1 ms 以 0.5 ms 估算）。系统工具不提供归属信息或周期性 MTR，降级时使用一次多样本探测。没有路由样本时，TCP 可参考连接结果，UDP 会发送一个空数据报测试终点，无回复时状态未知。工具不可用或部分超时将标记在 evidence 的 route 项，不改变 RTMP 结论。
