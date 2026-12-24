# 离线云端标准库归档（仅本地生成）

`assets/stdlib.zip` **不再随本仓库分发**，也不随二进制分发；它已被 `.gitignore` 忽略，需在本地由 [plantuml-stdlib 固定版本](https://github.com/plantuml/plantuml-stdlib/tree/6a9993f714ef61f4cd565726531d142151f86389) 生成后用于开发/测试。`build.rs` 在缺少该归档时会内嵌一个合法空 ZIP：程序仍可构建和运行，但 `awslib`/`awslib20`、`azure`、`gcp`/`gcp2026`、`k8s` 的 include 会解析失败；C4 与内置主题由 `plantuml-core` 独立提供，不受影响。

归档包含 `awslib20`、`azure`、`gcp2026`、`k8s` 目录中的 1,466 个 PUML 文件及附带说明。文件路径统一为小写，16z 精灵转换为相同像素的 16 级灰度文本。内核在运行时对 AWS 实体优先使用随附精灵。`awslib` 映射到 `awslib20`，`gcp` 映射到 `gcp2026`。常见 AWS EC2、Azure VM 和 C4 已验证，其他宏及组合未逐一验证。

## 本地生成命令

```sh
mkdir -p .tools
curl -fLsS https://codeload.github.com/plantuml/plantuml-stdlib/zip/6a9993f714ef61f4cd565726531d142151f86389 -o .tools/stdlib.zip
python3 scripts/pack_stdlib.py .tools/stdlib.zip
```

## 上游来源与许可

各资源沿用来源文件中的版权和许可声明，详情见仓库根 [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md)：

- `awslib20`：[aws-icons-for-plantuml](https://github.com/awslabs/aws-icons-for-plantuml)，图标由 Amazon.com, Inc. 或其关联方所有，按各文件中的 CC-BY-ND-2.0 等声明使用；代码为 MIT。
- `azure`：[Azure-PlantUML](https://github.com/plantuml-stdlib/Azure-PlantUML)，MIT；图标另需注意 Microsoft 的相关条款。
- `gcp2026`：[gcp2026 / plantuml-stdlib](https://github.com/plantuml/plantuml-stdlib/tree/6a9993f714ef61f4cd565726531d142151f86389/stdlib/gcp2026)，README 标注 Apache-2.0，图标源自 Google Cloud 官方图标。
- `k8s`：[kubernetes-PlantUML](https://github.com/plantuml-stdlib/kubernetes-PlantUML)，MIT。

压缩包内还包含各库自身的 README；AWS 文件头保留版权与许可声明，其他库的许可证以其上游仓库为准。C4 由 `plantuml-core` 独立提供，不在此归档内。

## 分发限制

`scripts/pack_stdlib.py` 会转换 16z 精灵并改写路径；生成的 `assets/stdlib.zip` 以及内嵌它的二进制**仅供本地开发/测试，不得提交或再分发**。请勿对 `assets/stdlib.zip` 使用 `git add -f`。
