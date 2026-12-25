# rkroki

[![CI](https://github.com/xiangcaigen/rkroki/actions/workflows/ci.yml/badge.svg)](https://github.com/xiangcaigen/rkroki/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[下载预编译包](https://github.com/xiangcaigen/rkroki/releases)

在本机渲染 PlantUML、Mermaid、Graphviz 和 D2，输出 SVG、PNG、PDF；单个 Rust 可执行文件，附带 Kroki 风格 HTTP 服务。

不需要 JVM、浏览器或外部 `dot`。适合在离线环境生成图表，也适合给 Markdown 预览插件当本机渲染后端。

![PlantUML 时序图示例](examples/sequence.png)

更多图源与预览见 [examples/gallery.md](examples/gallery.md)，接口实现见 [src/server.rs](src/server.rs)。

## 目录

- [特性](#特性)
- [安装](#安装)
- [快速开始](#快速开始)
- [命令行用法](#命令行用法)
- [HTTP 服务](#http-服务)
- [云端标准库](#云端标准库)
- [编辑器与 macOS 预览](#编辑器与-macos-预览)
- [开发与测试](#开发与测试)
- [发布](#发布)
- [许可证与声明](#许可证与声明)

## 特性

- 四种引擎：PlantUML（含 C4）、Mermaid、Graphviz、D2，三份输出格式：SVG、PNG、PDF。
- 一个二进制同时提供 `render`、`encode`、`serve` 三个子命令；`serve` 在独立子进程中渲染并带超时与内存上限。
- HTTP 服务实现 Kroki 常用接口子集，带内存缓存、磁盘缓存（可选）、请求体限制和并发合并。
- 预览请求支持 `x-rkroki-preview` 与 `x-rkroki-revision`，连续编辑时旧版本渲染会被拒绝或取消。

## 安装

### 预编译包

从 [GitHub Releases](https://github.com/xiangcaigen/rkroki/releases) 下载对应平台的归档（当前版本 0.4.6）：

| 归档 | 平台说明 |
| --- | --- |
| `rkroki-vX.Y.Z-linux-x86_64.tar.gz` | Ubuntu 22.04 构建，需 glibc 2.35+ |
| `rkroki-vX.Y.Z-macos-universal.tar.gz` | macOS arm64 + x86_64 universal |
| `rkroki-vX.Y.Z-windows-x86_64.zip` | Windows x86_64 |
| `rkroki-vX.Y.Z-windows-arm64.zip` | Windows 11 on ARM（aarch64），例如 Apple Silicon 上 Parallels Desktop 里的 Windows |

解压后直接运行顶层目录里的 `rkroki`（Windows 为 `rkroki.exe`）。每个归档还包含 [LICENSE](LICENSE)、[README.md](README.md)、[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 与 [licenses/](licenses/) 下的许可文件。发布二进制不包含云端标准库归档，需要 `awslib`/`azure`/`gcp`/`k8s` 时见[云端标准库](#云端标准库)。

#### Windows 说明

- 预编译包已静态链接 CRT，不需要安装 VC++ 运行库。
- 双击 `rkroki.exe` 会显示帮助并等待按 Enter；日常使用请在终端（cmd / PowerShell）里运行 `rkroki serve`。
- 发布包没有代码签名，首次运行时 SmartScreen 会提示“Windows 已保护你的电脑”：点“更多信息”→“仍要运行”；可用 `Get-FileHash` 对照 Release 里的 `SHA256SUMS` 校验文件完整性。
- ARM64 包由 x64 runner 交叉编译，CI 只做构建和 PE 校验（x64 Windows 不能执行 ARM64 程序），运行行为需要自行验证。

### 从源码构建

需要支持 edition 2024 的 Rust stable 工具链。PNG 和 PDF 渲染需要本机字体；浏览器显示 SVG 时使用中文字体回退链。

```sh
cargo build --locked --release
./target/release/rkroki --version
```

预期输出：

```text
rkroki 0.4.6
```

## 快速开始

渲染仓库自带示例，主题与 `skinparam` 直接通过命令行传入：

```sh
./target/release/rkroki render examples/sequence.puml --theme cerulean --skinparam 'ArrowColor=#1565C0' -o order.svg
ls order.svg
```

预期输出：

```text
order.svg
```

仓库里也备有同一示例的 [examples/sequence.svg](examples/sequence.svg)，可直接在浏览器中查看。省略输入文件时从标准输入读取，省略输出文件时写到标准输出：

```sh
printf 'Alice -> Bob: hello\n' | ./target/release/rkroki render -f svg | head -c 80
```

预期输出：

```text
<svg contentStyleType="text/css" data-diagram-type="SEQUENCE" height="130px" pre
```

想立刻体验 HTTP 接口，先启动回环服务，再用 curl 发请求：

```sh
./target/release/rkroki serve --listen 127.0.0.1:18080
```

在另一个终端运行：

```sh
curl -fsS http://127.0.0.1:18080/health
curl -fsS --data-binary @examples/sequence.puml http://127.0.0.1:18080/plantuml/svg -o order.svg
```

第一条命令的预期输出为 `ok`，第二条命令生成 `order.svg`。

服务没有身份验证，建议只监听回环地址。同一端口只启动一次。

## 命令行用法

| 子命令 | 作用 |
| --- | --- |
| `render [OPTIONS] [INPUT]` | 渲染文件或标准输入，格式默认取输出扩展名，否则为 SVG |
| `encode [INPUT]` | 输出 Kroki GET 请求所需的 zlib + URL 安全 Base64 源码段 |
| `serve [OPTIONS]` | 启动 HTTP 服务 |

`render` 常用参数：`-t/--engine`（`plantuml`、`mermaid`、`graphviz`、`d2`，默认 `plantuml`）、`-f/--format`（`svg`、`png`、`pdf`）、`-o/--output`、`--theme`、`--skinparam`（可重复）、`--reference-layout`、`--tiles`、`--include-root`。`-f` 优先于输出文件扩展名；PlantUML 省略 `@startuml`/`@enduml` 时自动包装。

```sh
bin=./target/release/rkroki
$bin render examples/ports.puml -o ports.svg
$bin render examples/cloud.puml -o cloud.pdf
$bin render -t mermaid examples/flow.mmd -o flow.png
$bin render -t graphviz examples/pipeline.dot -o pipeline.svg
$bin render -t d2 examples/infra.d2 -o infra.pdf
$bin render --reference-layout examples/class.puml -o class.svg
```

超大图可以按像素预算等比缩放，或导出原尺寸分片和 `manifest.json`。`--tiles DIR` 要求目标目录不存在，边长范围 128 到 4000，最多 512 张或 5.12 亿像素。

```sh
$bin render -f png "${TMPDIR:-/tmp}/large.puml" -o large.png
$bin render -f png "${TMPDIR:-/tmp}/large.puml" --tiles large-tiles --tile-size 2048
```

渲染细节：默认布局保留日常预览行距，`--reference-layout` 使用确定性 SVG 测试的字体度量；甘特图共用时间轴行的任务在默认预览中分行显示日期和时长，参考布局保留单行表格。PNG 和 PDF 需要本机字体，PDF 会把文字转为矢量轮廓，因此不能直接选中或搜索文字。标准库位图保持栅格形式。完整参数以 `$bin render --help`、`$bin serve --help` 为准。

## HTTP 服务

`plantuml`、`c4plantuml`、`mermaid`、`graphviz`、`d2` 五个引擎都支持以下路由（实现见 [src/server.rs](src/server.rs)）：

| 方法与路径 | 说明 |
| --- | --- |
| `POST /{engine}/{svg\|png\|pdf}` | 请求体为源码，按路径指定输出格式 |
| `POST /{engine}` | 按 `Accept` 选格式，默认 SVG |
| `GET /{engine}/{format}/{encoded}` | `encoded` 为 `encode` 子命令生成的源码段 |
| `GET /{engine}/source/{encoded}` | 还原 GET 请求的原始源码 |
| `POST /` | JSON 请求，支持 `diagram_type`、`diagram_source`、`output_format`、`diagram_options` |
| `GET /health`、`GET /health/render`、`GET /metrics` | 存活探针、实际渲染探针、运行指标 |

`c4plantuml` 复用 PlantUML 解析器与内置 C4 include。

```sh
base=http://127.0.0.1:18080
curl -fsS "$base/health/render"
curl -fsS "$base/metrics"
curl -fsS --data-binary @examples/sequence.puml "$base/plantuml/svg" -o order.svg
curl -fsS -H 'Accept: application/pdf' --data-binary @examples/flow.mmd "$base/mermaid" -o flow.pdf
curl -fsS -H 'Content-Type: application/json' \
  -d '{"diagram_type":"plantuml","diagram_source":"A -> B: hi","output_format":"svg","diagram_options":{"theme":"cerulean","skinparam":{"BackgroundColor":"#DDEEFF"}}}' \
  "$base/" -o styled.svg

code=$(./target/release/rkroki encode examples/activity.puml)
curl -fsS "$base/plantuml/svg/$code" -o activity.svg
curl -fsS "$base/plantuml/source/$code" | diff examples/activity.puml -
```

GET 编码可逆，长图和敏感内容建议用 POST。PlantUML 的 POST 也接受 `Kroki-Diagram-Options-Theme`，JSON 中的 `theme` 优先；`skinparam` 选项值使用字符串，实际支持程度由内核决定，图中已有的设置会覆盖插入的设置。错误图返回 HTTP 400 和转义后的 SVG，行号来自内核或短输入定位，包含宏或额外样式行时可能偏移。

<details>
<summary>预览请求头与诊断头</summary>

带 `x-rkroki-preview` 的请求用于编辑器连续预览。客户端需自己发送该头（非空且不超过 128 字节）。

- 仅带 `x-rkroki-preview` 时，同一标识的后来者会取消先前在途请求，旧请求返回 409，计入 `cancelled`。
- 再加 `x-rkroki-revision`（无符号十进制整数，至多 20 位且可解析为 u64）时，两个头必须成对且各恰好一个，否则返回 400。同一 preview 分组在最近一次完成后 300 秒内记住最大版本号：不大于它的请求（含不带 revision 的旧式请求）直接返回 409 空响应体，不查缓存、不取消在途的新版本渲染，计入 `/metrics` 的 `stale_previews`；更大的 revision 取代在途请求。带合法 revision 的响应（含 400/409/503）回显规范化后的 `x-rkroki-revision`，头校验失败的 400 不回显。历史最多跟踪 1024 个分组，过期条目可清理，清理后仍满返回 503。
- 可选请求头 `x-rkroki-timing: 1` 用于诊断：响应带 `x-rkroki-request-ns`；仅当本次实际执行了 worker 渲染时，才额外带 `x-rkroki-queue-ns`（等待 worker 许可）和 `x-rkroki-worker-ns`（含进程通信）。缓存命中或合并等待没有后两项。
- `/metrics` 的 `by_format` 按 svg、png、pdf 统计 completed、request_ns 及实际执行的 executions、queue_ns、worker_ns；健康探针不计入该分组。

</details>

<details>
<summary>运行边界与限制</summary>

- 缓存未命中时复用独立子进程渲染。每次渲染默认限时 10 秒，超时终止并返回 504；macOS 与 Linux 约每 10 ms 采样单进程 RSS，超出 512 MiB 时终止并返回 413。采样可能漏过瞬时峰值，无法读取 RSS 时仅时间限制生效。内存阈值不包括其他进程、HTTP 缓存和请求体。CLI 单图渲染未启用进程监控。
- 空闲超过 `--idle-secs`（默认 300 秒）的子进程会被回收；所有子进程采样 RSS 合计超过 `--total-mib`（默认 1024 MiB）时先回收空闲进程，仍超限返回 413。
- Moka 按引擎、格式、应用样式后的源码摘要缓存 1 小时，容量默认约 64 MiB；请求体上限 512 KiB，源码 256 KiB，SVG 8 MiB。PNG 超过 1600 万像素时等比缩放到预算内，需要原尺寸时用 `--tiles`。并发合并同图，活跃与排队的不同图合计最多为 `jobs` 的四倍，过载返回 503；支持 `X-Cache`、`ETag` 与条件 GET。
- 默认禁止从本机及网络加载外部 include。`--include-root DIR` 允许读取该目录内的 `.puml`、`.iuml`、`.plantuml`、`.uml` 和 ZIP 依赖，仅对可信的本机图表使用；服务端的 `--include-root` 仅允许回环监听，命中本地依赖的图不进入任何缓存。服务没有身份验证，建议保持回环监听。
- 实现的是 Kroki 常用接口子集，未覆盖所有 Java PlantUML 宏、Kroki 选项及所有图表语言。Mermaid 和 D2 使用原生 Rust 子集，特殊语法、布局与样式可能存在差异。

</details>

常用服务参数：`--listen`（默认 `127.0.0.1:8000`）、`-j/--jobs`、`--cache-mib`、`--timeout-ms`、`--memory-mib`、`--total-mib`、`--idle-secs`、`--warmup`。以下两项默认关闭，按需启用：

```sh
bin=./target/release/rkroki
$bin serve --listen 127.0.0.1:18080 --disk-cache ~/.cache/rkroki --disk-mib 128 --disk-ttl-secs 86400
$bin serve --listen 127.0.0.1:18080 --include-root /path/to/workspace
```

## 云端标准库

`awslib`/`awslib20`、`azure`、`gcp`/`gcp2026`、`k8s` 的归档 `assets/stdlib.zip` 不随仓库分发，也不内嵌进发布二进制。原因是上游 AWS 图标使用 CC-BY-ND-2.0 等许可，Azure、GCP、K8s 各有自己的版权与条款；详情见 [assets/README.md](assets/README.md) 和 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

不生成该归档也能构建并通过测试，只是上述 include 无法解析（`cargo test` 会跳过依赖归档的少量用例）。C4 与内置主题由 `plantuml-core` 独立提供，不受影响。

需要本地开发或测试这些图库时，从 plantuml-stdlib 固定 commit 生成归档：

```sh
mkdir -p .tools
curl -fLsS https://codeload.github.com/plantuml/plantuml-stdlib/zip/6a9993f714ef61f4cd565726531d142151f86389 -o .tools/stdlib.zip
python3 scripts/pack_stdlib.py .tools/stdlib.zip
```

`assets/stdlib.zip` 已被 `.gitignore` 忽略。生成的归档及内嵌它的二进制仅供本地开发/测试，请勿提交或再分发。

## 编辑器与 macOS 预览

用项目根目录打开 VS Code，通过 Markdown Preview Enhanced 打开 [examples/gallery.md](examples/gallery.md)，按 `⌘K` 再按 `V`。如果旧窗口缓存了旧地址，执行 `Developer: Reload Window`。

[工作区设置](.vscode/settings.json)把 `plantuml`、`puml` 和显式的 `kroki-*` 块发往 `127.0.0.1:18080`。Mermaid、Graphviz、D2 分别使用 `kroki-mermaid`、`kroki-graphviz`、`kroki-d2` 语言标记；其他未支持的 `kroki-*` 不会自动转发给公共服务。想恢复插件此前的其他图表配置，可删除 `markdown-preview-enhanced.krokiServer` 一行并修正 JSON 逗号。[tasks.json](.vscode/tasks.json) 也提供启动与重启预览服务的任务。

macOS 上可用 [scripts/macos-service.sh](scripts/macos-service.sh) 安装为 LaunchAgent，无需 sudo：

```sh
scripts/macos-service.sh install
scripts/macos-service.sh status
scripts/macos-service.sh restart
scripts/macos-service.sh uninstall
```

安装后由 `~/Library/LaunchAgents/local.rkroki.preview.plist` 以 `--warmup` 启动本工程的 `target/release/rkroki`，监听 `127.0.0.1:18080`。移动项目或执行 `cargo clean` 前先卸载。其他平台手动运行 `serve` 即可。

## 开发与测试

CI（[.github/workflows/ci.yml](.github/workflows/ci.yml)）在推送到 main 或提 PR 时运行以下三项：

```sh
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
```

主项目共有 63 项测试，覆盖渲染、布局、HTTP、性能与版本兼容。仓库还提供几组辅助脚本：

```sh
python3 scripts/gallery.py                                      # 用当前 VS Code 配置的服务验证五个示例
python3 scripts/bench.py                                        # 自动开启临时回环服务
ENGINE=cloud FORMATS=svg python3 scripts/bench.py                # ENGINE 也可填 mermaid、graphviz、d2
python3 scripts/regression.py "${TMPDIR:-/tmp}/rkroki-vega.csv"
REFERENCE=1 python3 scripts/regression.py "${TMPDIR:-/tmp}/rkroki-reference.csv"
python3 scripts/mpe_replay.py                                   # 按插件 0.8.42 的请求方式回放五个示例
cargo build --release --locked --example pixel_diff
python3 -B scripts/test_visual.py                               # 验证视觉检查器
```

回归对比需要上游夹具时，从 plantuml 固定 tag 下载到被忽略的 `.tools/` 目录：

```sh
mkdir -p .tools
curl -fLsS https://codeload.github.com/plantuml/plantuml/zip/refs/tags/v1.2026.9 -o .tools/fixtures.zip
```

内存与延迟的手动复测可用 `python3 scripts/bench_manual.py --memory`（没有旧版对照二进制时加 `--current-only`），报告写到被忽略的本地目录，不重启常驻服务。

## 发布

推送 `v*` tag（例如 `git tag v0.4.6 && git push origin v0.4.6`）会触发 [.github/workflows/release.yml](.github/workflows/release.yml)：四个平台并行构建并打包（Linux、Windows x86_64、Windows ARM64、macOS），其中 Linux job 在构建前先执行与 CI 相同的 `fmt`、`clippy`、`test` 检查，任一步失败都不会发布；全部成功后生成 `SHA256SUMS` 并发布到 [GitHub Releases](https://github.com/xiangcaigen/rkroki/releases)。也可以在 Actions 页面通过 `workflow_dispatch` 指定一个已存在的 tag 手动触发。

tag 版本必须与 [Cargo.toml](Cargo.toml) 的 `version` 一致，否则构建中止。打包逻辑见 [scripts/package_release.py](scripts/package_release.py)。四个归档均不含云端标准库归档，`awslib`/`azure`/`gcp`/`k8s` 的 include 不可用；C4 与内置主题可用。

## 许可证与声明

本项目自身源码以 MIT 许可证发布，见 [LICENSE](LICENSE)（Copyright (c) 2026 rkroki contributors）。第三方组件保留各自版权与许可：修改版 `plantuml-core`、C4-PlantUML 与 puml-themes 为 MIT；`graphviz-pure` 为 EPL-2.0（部分为 `EPL-2.0 AND MIT`）；`d2-render` 为 `MIT AND MPL-2.0`。完整清单与许可原文见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 和 [licenses/](licenses/)。云端图库不随仓库或发布二进制分发，来源与许可见 [assets/README.md](assets/README.md)。

本项目是独立、非官方的兼容实现，与 Kroki/Yuzutech、PlantUML 等项目无关联，未复制 Kroki 的源码或资源。AWS、Azure、Google Cloud、Kubernetes、PlantUML、Kroki、Mermaid、Graphviz、D2 等名称与标识归各自权利人所有，仅作说明性与兼容性指代，不表示背书或关联关系。
