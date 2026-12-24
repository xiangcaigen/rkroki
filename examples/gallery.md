# 本地图表预览

在 Markdown Preview Enhanced 中打开预览。每段代码都走工作区配置的本机服务。

## 订单查询 · PlantUML

```plantuml
@startuml
!theme cerulean
skinparam ArrowColor #1565C0
actor 用户
participant 订单服务
用户 -> 订单服务: 查询订单
订单服务 --> 用户: 返回明细
@enduml
```

## 云上任务 · AWS 和 Azure

```plantuml
@startuml
!include <awslib/AWSCommon>
!include <awslib/Compute/EC2>
!include <azure/AzureCommon>
!include <azure/Compute/AzureVirtualMachine>
EC2(web, "Web", "EC2")
AzureVirtualMachine(vm, "Worker", "Azure VM")
web --> vm : sync
@enduml
```

## 缓存流程 · Mermaid

```kroki-mermaid
flowchart LR
  A[Client] --> B{Cache}
  B -->|Hit| C[Response]
  B -->|Miss| D[Render]
  D --> C
```

## 导出链路 · Graphviz

```kroki-graphviz
digraph Pipeline {
  rankdir=LR; node [shape=box, style="rounded,filled", fillcolor="#DBEAFE"];
  Source -> Layout -> SVG; SVG -> PNG; SVG -> PDF;
}
```

## 服务关系 · D2

```kroki-d2
client -> service: request
service -> cache: lookup
cache.shape: cylinder
```
