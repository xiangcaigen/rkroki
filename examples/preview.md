# 订单查询

```plantuml
@startuml
actor "用户" as User
participant "订单服务" as API
database "数据库" as DB
User -> API: 查询订单 #1024
API -> DB: 读取订单
DB --> API: 返回订单明细
API --> User: 200 OK
@enduml
```
