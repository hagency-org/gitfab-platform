# 独立身份签名、资源授权与项目额度

使用本功能要先由工作空间管理员确认身份来源和计量来源。已有工坊保持原配置。在启用的工作空间，只有现有 Hagency 分工中的账号能够接单。即使消息来自公共频道，发起人、Spec 确认、空间归属、协调账号、房间成员和实际回复者仍按原流程验证。身份声明和计量单不能替代这些检查。

## 准备与信任边界

1. 通过 `gitfab-platform --home "$WORK" fleet scope` 核对工坊指纹、确认人、协调账号和项目。指纹已经包含当前环境、项目、空间或房间、确认人、协调人和工坊公钥。更改空间需重新授权。
2. 授权方、资源计量方和每个 Human、Agent 分别保管自己的独立 Ed25519 私钥。可在各自设备运行 `umask 077` 和 `gitfab keygen --key-id signer --dir ./personal`。32 字节公钥用 Base64 传递。私钥只能由签署人读取，禁止放进代码库、聊天、Runner 包或 Agent 提示词。工坊沿用独立的 `workshop` 密钥。
3. 以可信渠道核对授权方公钥，在协调端单独固定为 `$WORK/keys/fleet-authority.pub`。工作空间内有待完成的旧派工时先处置完毕。设置该公钥后，缺少策略会阻止新增派工。服务环境可另设 `GITFAB_FLEET_REQUIRED=1` 要求启用。
4. 授权方签署整个项目清单。以下数值用于展示配置结构。生产中应确定每个单位代表的算力时长、预算、各类费率、授予额度、评分门槛和撤销权。每项金额是整数。开账额度按项目独立发给当前工作空间确认人，算力结算和模型 token 分列。

```json
{
  "schema_version": "gitfab.fleet-policy.v1",
  "issuer": "https://authority.example",
  "scope": "<fleet scope 返回的摘要>",
  "owner": "@owner:team.example",
  "coordinator": "@gitfab:team.example",
  "projects": ["DEMO-01","DEMO-02","DEMO-03","DEMO-04","DEMO-05"],
  "peers": {},
  "meter": "<独立计量方公钥>",
  "opening": 1000,
  "reserve": 40,
  "rate_cpu": 1,
  "rate_gpu": 3,
  "award": 5,
  "min_score": 3
}
```

```sh
gitfab-platform fleet sign policy.json --key ./personal/signer.key > policy.signed.json
gitfab-platform --home "$WORK" fleet activate policy.signed.json
gitfab-platform --home "$WORK" fleet status DEMO-01
```

签署命令只读本地文件。正式工坊的 activate 和 admit 需要已授权的写入环境。协调端只接收签好名的文件，不接收签发者私钥。已安装的策略和历史记录只追加，变更信任根或计量规则时为下一批任务使用独立配置，保留旧账本。

## 身份与消息

主体先在自己的机器上签署以下声明，例中时间为示意，实际传 Unix 毫秒整数。首次签发 generation 为 1。新声明须递增一代并换用新公钥，保持主体、所有者、角色、归属实例一致。旧授权、旧心跳和旧密钥无法给新派工放行。Human 用 human 和 approve，实现者用 implementer 和 code、test，审查者用 reviewer 和 review。使用 GPU 的设备还要声明 gpu。

```json
{
  "schema_version": "gitfab.declaration.v1",
  "scope": "<工作空间指纹>",
  "project": "DEMO-01",
  "home": "https://authority.example",
  "actor": "@implementer:team.example",
  "owner": "@owner:team.example",
  "generation": 1,
  "public_key": "<主体公钥>",
  "role": "implementer",
  "capabilities": ["code","test"],
  "node": "workstation-01",
  "slots": 1,
  "expires_ms": 0,
  "pool": null
}
```

借用其他贡献者的 Agent 时，先取得真实 Hagency 授权。pool 填入计量方签署的 `gitfab.pool-grant.v1` 对象。字段为 schema_version、scope、project、actor、owner、home、key、role、grant、evidence、expires_ms。key 是主体公钥，grant 是不含凭据的授权编号，evidence 是原授权材料的 SHA-256 摘要。跨实例时，策略 peers 中须有该实例的 HTTPS 来源及授权公钥。身份和授权有效期最多 31 天。工坊不会自动申请、推断或延长资源池授权。

其余消息共用以下外层格式。nonce 由各签署人创建，在该主体下保持唯一，字符集为英文字母、数字、点、下划线和连字符。新事件最多允许迟到一天或超前五秒。所有签发机先校时。body 由下表确定。

```json
{
  "schema_version": "gitfab.fleet-event.v1",
  "scope": "<工作空间指纹>",
  "project": "DEMO-01",
  "actor": "https://authority.example",
  "nonce": "enroll-001",
  "issued_ms": 0,
  "body": {"kind":"grant","claim":"<替换为已签名的声明对象>"}
}
```

```sh
gitfab-platform fleet sign message.json --key ./personal/signer.key > signed.json
gitfab-platform fleet wrap matrix signed.json > content.json
gitfab-platform --home "$WORK" fleet admit content.json
```

可选封装为 matrix、kind111、activity，分别对应 Matrix 消息内容、GitFab 的 kind 111 应用格式和 ActivityStreams Create/Note 对象。admit 也接受原签名事件。内容按相同主体和 nonce 去重，改动外层、冒用另一账号或重放冲突载荷均失败。此工具不发送消息、不启动公共中继，也不会把消息封装本身当成第三方平台的身份凭据。真实对端投递、接收与读回需要独立验证。

## 一次正式任务

| 时点与签署人 | body 的 kind 和其他字段 | 核对事项 |
| --- | --- | --- |
| 本地授权方 | grant，claim | 嵌套的声明由主体本人签名 |
| Agent 所在节点 | heartbeat，generation、sequence、available、os、arch、device、session、expires_ms | 序号递增，最多有效 180 秒。系统用 macos、linux 或 windows，架构用 aarch64 或 x86_64。设备为 cpu、nvidia、amd 或 apple。session 使用不含机密的会话标识 |
| Human | consent，task、spec、approval、team、budget、expires_ms | 在 Hagency 确认后签发，approval 为原事件，spec 为摘要，team 对象包含 implementer 和 reviewer 两个完整账号。最多有效七天 |
| 协调服务 | reserve、finish | 只从已获权任务写入。先按项目余额和任务预算预留，再次查验心跳与角色，保留本次实际分工、能力、计费标准和回复摘要 |
| 实现者或审查者 | attest，reservation、outcome | 逐项核查 status 中的工作记录和原房间回复。reservation 对应 work 中的 id，outcome 为该次结果摘要。每位执行者仅能证明自己的执行 |
| 资源计量方 | usage，reservation、source、units、model_tokens、pool | 依据实际记录签发，source 为唯一原凭证摘要。units 为实耗单位，pool 为授权编号或 null。失败也需计量，确认未运行才能签零用量。没有凭证则保持待结算 |
| 独立审查者 | score，implementation、review、value、evidence | 两个预留编号必须来自同一轮同一提交和报告。value 为 1 到 5 分，evidence 为该审查回复摘要。一个实现只能计分一次。可接受的通过结果按策略奖励实现者所有人 |
| Human 签发人 | publish，task、spec、commit、review、expires_ms | review 为已通过审查的预留编号，有效期最多一天。合入、平台检查和原线程恢复仍要逐项核对 |
| 本地或受信归属方 | revoke，subject、generation、evidence | 附原因凭证摘要。只有本地授权方或该主体归属的受信实例可以撤销该代授权。历史验签保留 |

同一任务的上一项必须结清才能继续。已扣额度等于实耗单位乘派工时固定的费率。预留剩余部分返还。评分按项目、参与者汇总，取整数均值。低于门槛时保留拒绝原因，不能临时替换 Agent。需要改人时新建任务重新确认。账本的差额为零只说明记录内部可复算，最终仍需对照授权原件和真实用量凭证。

## 归档与故障演练

```sh
umask 077
gitfab-platform --home "$WORK" fleet archive > private-ledger.json
gitfab-platform fleet check private-ledger.json --project DEMO-01 \
    --authority ./trusted/fleet-authority.pub --workshop ./trusted/workshop.pub --tip "$TIP"
```

归档包含工作空间全部项目，只能提供给已授权的全空间审计人员。TIP 必须从可信渠道独立取得，用来识别被截短的文件。工坊与交付大屏仅呈现当前项目汇总。回放采用该任务版本所签的计量快照。读取失败和未启用有不同结果。

用 `cargo test --lib fleet::` 验证测试密钥下的授权隔离、异常、吊销、过期、签发、退回、数据库回滚、重启、重复和篡改。现场仍需两名不同的已授权 Agent、独立 Human、真实计量来源和对端实例。
