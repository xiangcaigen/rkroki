# rkroki 0.4.5

在本机渲染 PlantUML、Mermaid、Graphviz 和 D2，输出 SVG、PNG 或 PDF。Rust 单文件程序，无需 JVM、浏览器或外部 dot；同时提供 Kroki 风格 HTTP 服务。本项目为独立实现，与 Kroki/Yuzutech、PlantUML 等项目无关联，以 MIT 许可发布。查看[预览示例](examples/gallery.md)、[接口实现](src/server.rs)与[第三方许可声明](THIRD_PARTY_NOTICES.md)。

## VS Code 和 macOS

以项目根目录打开 VS Code，使用 Markdown Preview Enhanced 打开 `examples/gallery.md`，按 `⌘K` 再按 `V`。如果旧窗口缓存了旧地址，可执行 `Developer: Reload Window`。

[工作区设置](.vscode/settings.json)将 `plantuml`、`puml` 和显式的 `kroki-*` 块发往本机。要使用原生 Rust 渲染 Mermaid、Graphviz 或 D2，语言标记分别用 `kroki-mermaid`、`kroki-graphviz`、`kroki-d2`。其他未支持的 `kroki-*` 不会自动转发给公共服务。若要恢复插件此前的其他图表配置，可删除 `markdown-preview-enhanced.krokiServer` 一行并修正 JSON 逗号。

macOS 上可通过脚本安装为 LaunchAgent：

```sh
scripts/macos-service.sh install    # 首次安装或卸载后重新安装
scripts/macos-service.sh status
scripts/macos-service.sh restart  # 重新编译后使用
scripts/macos-service.sh uninstall  # 关闭并移除登录项
```

安装后使用 `~/Library/LaunchAgents/local.rkroki.preview.plist` 启动本工程的 `target/release/rkroki`，并带 `--warmup` 预热。移动项目或执行 `cargo clean` 前先卸载。其他平台可手动运行服务。同一端口只启动一次。

## 构建与命令行

可选：生成云端标准库归档（不随仓库分发，仅供本地开发/测试）。不执行也能构建并通过测试，只是 `awslib`/`azure`/`gcp`/`k8s` 的 include 不可用（`cargo test` 会跳过依赖归档的少量用例）；C4 与内置主题仍正常工作。生成的 `assets/stdlib.zip` 已被 `.gitignore` 忽略，请勿提交或分发内含它的二进制（上游图标有各自许可，见 [assets/README.md](assets/README.md) 和 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)）。

```sh
mkdir -p .tools
curl -fLsS https://codeload.github.com/plantuml/plantuml-stdlib/zip/6a9993f714ef61f4cd565726531d142151f86389 -o .tools/stdlib.zip
python3 scripts/pack_stdlib.py .tools/stdlib.zip
```

构建与使用：

```sh
cargo build --locked --release
bin=./target/release/rkroki
$bin render examples/sequence.puml --theme cerulean --skinparam 'ArrowColor=#1565C0' -o order.svg
$bin render examples/ports.puml -o ports.svg
$bin render examples/cloud.puml -o cloud.pdf
$bin render -t mermaid examples/flow.mmd -o flow.png
$bin render -t graphviz examples/pipeline.dot -o pipeline.svg
$bin render -t d2 examples/infra.d2 -o infra.pdf
printf 'Alice -> Bob: hello\n' | $bin render -f svg > hello.svg
$bin render --reference-layout examples/class.puml -o class.svg
# 超大图：整图按像素预算等比缩放，或导出原尺寸分片和 manifest.json
$bin render -f png "${TMPDIR:-/tmp}/large.puml" -o large.png
$bin render -f png "${TMPDIR:-/tmp}/large.puml" --tiles large-tiles --tile-size 2048
# 仅在没有登录服务时运行
$bin serve --listen 127.0.0.1:18080 --jobs 4 --timeout-ms 10000 --memory-mib 512 --cache-mib 64 \
  --total-mib 1024 --idle-secs 300 --warmup
# 以下两项默认关闭，按需启用
$bin serve --listen 127.0.0.1:18080 --disk-cache ~/.cache/rkroki --disk-mib 128 --disk-ttl-secs 86400
$bin serve --listen 127.0.0.1:18080 --include-root /path/to/workspace
```

`--tiles DIR` 要求目录不存在，边长范围 128～4000，最多 512 张或 5.12 亿像素。`render` 和 `encode` 省略输入时读取标准输入。`-f` 优先于扩展名。PlantUML 省略起止标记时自动包装。`--reference-layout` 使用官方确定性 SVG 测试的字体度量。默认布局保留日常预览行距。甘特图共用时间轴行的任务在默认预览中分行显示日期和时长；参考布局保留原版的单行表格。浏览器使用中文字体回退链，PNG 和 PDF 需要本机字体。PDF 将文字转为矢量轮廓，不能直接选择和搜索文字。标准库位图保持栅格形式。

## HTTP

`plantuml`、`c4plantuml`、`mermaid`、`graphviz`、`d2` 都支持 `POST /{engine}/{svg|png|pdf}`、`GET /{engine}/{format}/{encoded}` 和 `GET /{engine}/source/{encoded}`。`c4plantuml` 复用 PlantUML 解析器，使用标准 C4 include。`POST /{engine}` 根据一个 `Accept` 值选格式，默认 SVG。JSON 支持根路径和显式格式路径。

```sh
base=http://127.0.0.1:18080
curl -fsS "$base/health"
curl -fsS "$base/health/render"   # 实际渲染一张探针图
curl -fsS "$base/metrics"         # 请求、命中、错误、取消、旧 revision 拒绝、渲染耗时、工作进程
curl -fsS --data-binary @examples/sequence.puml "$base/plantuml/svg" -o order.svg
curl -fsS -H 'Accept: application/pdf' --data-binary @examples/flow.mmd "$base/mermaid" -o flow.pdf
curl -fsS -H 'Content-Type: application/json' -d '{"diagram_type":"plantuml","diagram_source":"A -> B: hi","output_format":"svg","diagram_options":{"theme":"cerulean","skinparam":{"BackgroundColor":"#DDEEFF"}}}' "$base/" -o styled.svg
code=$(./target/release/rkroki encode examples/activity.puml)
curl -fsS "$base/plantuml/svg/$code" -o activity.svg
curl -fsS "$base/plantuml/source/$code" | diff examples/activity.puml -
```

GET 编码为 UTF-8、zlib、URL 安全 Base64，源码可逆。长图和敏感内容建议用 POST。请求带 `x-rkroki-preview` 时，同一标识的旧请求返回 409，客户端需要自己发送这个头。PlantUML 的 POST 也可用 `Kroki-Diagram-Options-Theme`，JSON 中的 `theme` 优先。`skinparam` 选项值用字符串，实际支持程度由内核决定。图中已有的设置可覆盖插入的设置。错误图返回 HTTP 400 和转义后的 SVG，行号来自内核或短输入定位，包含宏或额外样式行时可能偏移。卡片同时显示估算列号（首个非空白字符）和前后各一行。

仅带 `x-rkroki-preview`、不带 `x-rkroki-revision` 的旧式请求语义不变：同一标识的后来者取消先前在途请求（旧请求返回 409，计入 `cancelled`）。

连续编辑可再加 `x-rkroki-revision`：无符号十进制整数，至多 20 位数字且可解析为 u64；它与 `x-rkroki-preview` 必须成对且各恰好一个，`x-rkroki-preview` 需恰好一个非空且 ≤128 字节，否则 400（重复的 `x-rkroki-preview` 头同样返回 400）。同一 preview 分组在最近一次完成后 300 秒内记住见过的最大版本号：`revision` 不大于它（含不带 revision 的旧式请求，视为更旧）时返回 409 空响应体，不查缓存、不取消在途的新版本渲染，计入 `/metrics` 的 `stale_previews`（不计 `errors`/`cancelled`）；更大的 revision 取代在途请求（旧请求 409，计 `cancelled`）。带合法 revision 的响应（含 400/409/503）回显 `x-rkroki-revision: <规范化的十进制值>`，头校验失败的 400 不回显。历史最多跟踪 1024 个分组，过期条目可清理，清理后仍满返回 503。

可选请求头 `x-rkroki-timing: 1` 用于诊断：响应带 `x-rkroki-request-ns`；仅当本次实际执行了 worker 渲染时再带 `x-rkroki-queue-ns`（等待 worker 许可）和 `x-rkroki-worker-ns`（含进程通信），缓存命中或合并等待没有这两项。

## 运行边界

- `serve` 在缓存未命中时复用独立子进程。每个进程默认限时 10 秒，超时终止并返回 504。macOS 和 Linux 约每 10 ms 采样单进程 RSS，超出 512 MiB 时终止并返回 413。采样可能漏过瞬时峰值，无法读取 RSS 时仅时间限制生效。内存阈值不包括其他进程、HTTP 缓存和请求体。CLI 单图和库函数直接渲染，未启用进程监控。
- 空闲超过 `--idle-secs`（默认 300 秒）的子进程会被回收。所有子进程的采样 RSS 合计超过 `--total-mib`（默认 1024 MiB）时先回收空闲进程，仍超限则返回 413。
- 已修复 Plasma 引用环导致的工作进程内存增长。内存回收和限制仍然启用。
- Moka 按引擎、格式、应用样式后的源码摘要缓存 1 小时，容量默认约 64 MiB。合并并发同图，活跃和排队的不同图合计最多为 `jobs` 的四倍。过载返回 503。支持 `X-Cache`、`ETag` 和条件 GET。请求体上限 512 KiB，源码 256 KiB，SVG 8 MiB。PNG 超过 1600 万像素时等比缩放到预算内，不再拒绝；需要原尺寸时用 `--tiles`。
- C4 由 plantuml-core 提供。AWS、Azure、GCP、K8s 标准库由本地生成的归档提供（不随仓库分发），来源与许可见 [assets/README.md](assets/README.md)。默认禁止从本机及网络加载外部 include。CLI 和服务（仅回环监听）的 `--include-root DIR` 可读取该目录内的 `.puml`、`.iuml`、`.plantuml`、`.uml` 和 ZIP 依赖，仅对可信的本机图表使用；服务命中本地依赖的图不进入任何缓存。服务没有身份验证，建议保持回环监听。
- 实现 Kroki 的常用接口子集。未覆盖所有 Java PlantUML 宏、Kroki 选项及所有图表语言。Mermaid 和 D2 使用原生 Rust 子集，特殊语法、布局、样式可能存在差异。

## 复测

在项目根目录运行 `python3 scripts/bench_manual.py --memory`（没有旧版对照二进制时加 `--current-only`，只测当前 release 且 HTTP 只跑一轮）；不重启常驻服务。HTTP 在临时端口按旧→新、新→旧各跑一轮，分别报告；SVG、PNG 另开新服务记录无串行预备的第一批四并发 MISS，不合并进常规 P99。保留交替导入 EC2/Lambda 和每次更改 PNG 标题的对照项。内存测试在原 10,000 张 SVG 外另用独立进程渲染 2,000 张混合云图与时序图。报告输出到 `verification/manual/<时间戳>/`（该目录已被 `.gitignore` 忽略）。

`/metrics` 的 `by_format` 按 svg、png、pdf 统计完成的请求（completed、request_ns）及完成的实际执行（executions、queue_ns、worker_ns）。queue_ns 是等待 worker 许可的累计耗时，worker_ns 包含进程通信。命中和合并等待不重复计为执行，健康探针不计入该分组。脚本在每组计时前后读取指标，旧版排队耗时显示为缺失。顶层 `stale_previews` 记录旧 revision 被拒（409）次数，不计入 `errors` 或 `cancelled`。

```sh
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
python3 scripts/gallery.py  # 通过当前 VS Code 配置的本机服务验证五个示例
python3 scripts/bench.py   # 自动开启临时回环服务
ENGINE=cloud FORMATS=svg python3 scripts/bench.py  # 也可填 mermaid、graphviz、d2
mkdir -p .tools
curl -fLsS https://codeload.github.com/plantuml/plantuml/zip/refs/tags/v1.2026.9 -o .tools/fixtures.zip
python3 scripts/regression.py "${TMPDIR:-/tmp}/rkroki-vega.csv"
REFERENCE=1 python3 scripts/regression.py "${TMPDIR:-/tmp}/rkroki-reference.csv"
python3 scripts/mpe_replay.py            # 按插件 0.8.42 的请求方式回放五个示例
cargo build --release --locked --example pixel_diff
python3 -B scripts/test_visual.py       # 验证视觉检查器
```

## 发布（GitHub Releases）

推送 `v*` tag（例如 `git tag v0.4.5 && git push origin v0.4.5`）会触发 [release.yml](.github/workflows/release.yml)：先运行与 [ci.yml](.github/workflows/ci.yml) 一致的检查（`cargo fmt --check`、`cargo clippy --locked --release --all-targets -- -D warnings`、`cargo test --locked --release`），再并行构建并发布三个平台的归档及校验和 `SHA256SUMS`：

- `rkroki-vX.Y.Z-linux-x86_64.tar.gz`（在 Ubuntu 22.04 构建，需 glibc 2.35+）
- `rkroki-vX.Y.Z-macos-universal.tar.gz`（arm64 + x86_64 universal）
- `rkroki-vX.Y.Z-windows-x86_64.zip`

每个压缩包顶层为 `rkroki-vX.Y.Z-<platform>/`，内含可执行文件（`rkroki` 或 `rkroki.exe`）、[LICENSE](LICENSE)、[README.md](README.md)、[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 与 [licenses/](licenses/) 下的全部许可文件。发布二进制不包含云端标准库归档（`assets/stdlib.zip` 不随仓库分发），因此 `awslib`/`azure`/`gcp`/`k8s` 的 include 不可用，C4 与内置主题可用。tag 版本必须与 [Cargo.toml](Cargo.toml) 的 `version` 一致，否则构建中止；也可在 Actions 页面通过 `workflow_dispatch` 指定一个已存在的 tag 手动触发。

## 许可证

本项目以 MIT 许可证发布，见 [LICENSE](LICENSE)。第三方组件（修改版 plantuml-core、C4-PlantUML、puml-themes、Rust 依赖等）按其各自许可分发，详情见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 与 [licenses/](licenses/)；云端图库不随仓库分发，来源与许可见 [assets/README.md](assets/README.md)。

本项目是非官方、独立的兼容实现，与 Kroki/Yuzutech、PlantUML 等项目无关联。AWS、Azure、Google Cloud、Kubernetes、PlantUML、Kroki、Mermaid、Graphviz、D2 等名称与标识归各自权利人所有，仅作说明性/兼容性指代使用。
