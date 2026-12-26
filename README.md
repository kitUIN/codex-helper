# ChatGPT 配置助手

ChatGPT 配置助手为 Windows（x64、arm64）上的 ChatGPT 桌面端配置本地编程功能。在服务商网站选好 API 密钥，下载并双击专属助手，即可完成桌面端检测、按需安装、配置和启动，无需手动复制密钥或编辑配置文件。

## 1. 完整功能流程

### 从下载到启动

| 步骤 | 用户操作与助手行为 |
| --- | --- |
| 1. 下载助手 | 在服务商网站选择密钥和电脑架构，确认推理地址，下载专属 EXE。如果网站提供「完全访问」，仅在需要解除沙盒限制并关闭操作审批时勾选。 |
| 2. 验证授权 | 双击 EXE。助手先在本机验签，再向配置服务发送 `check`，将短期授权绑定到本机实例。验证失败时停止，不安装桌面端，也不改写编程配置。 |
| 3. 准备桌面端 | 检查应用身份、版本和启动入口。已安装且符合要求时直接继续。未安装时优先通过 Microsoft Store 安装。 |
| 4. 获取配置 | 桌面端就绪后，助手发送 `apply`。服务端再次验权，通过后才返回 API 密钥、推理地址、供应商、模型和权限设置。 |
| 5. 保存配置 | 助手将密钥写入当前 Windows 用户的环境变量，在 `config.toml` 中引用变量名，并更新默认供应商、模型和推理强度。 |
| 6. 启动并退出 | Windows 接受启动请求后，进度达到 100%，助手自动退出。若桌面端已在运行，请退出后重新打开以加载配置。 |

**请勿转发专属 EXE。** 文件包含短期授权码，不含 API 密钥或签名私钥。授权到期后需重新下载，已经领取的 API 密钥仍按自身的有效期和撤销规则生效。

### 安装与本机配置

- **安装条件**　桌面端最低版本为 `26.1218.0.0`。已安装的版本过低时，请先更新。若缺少 WinGet，或商店出现特定网络或源错误，助手会请求管理员权限，下载并校验官方离线包。只有离线安装脚本需要提权。
- **配置位置**　默认写入 `%USERPROFILE%\.codex\config.toml`。若设置了 `CODEX_HOME`，该值须为绝对路径，助手会使用该目录下的 `config.toml`。
- **保留已有设置**　助手会更新自己创建且未被手动修改的供应商条目。遇到同名自定义条目时，会另建带数字后缀的条目。
- **本机凭据**　助手为密钥分配以 `CODEX_HELPER_API_KEY_` 开头的用户环境变量。同一用户运行的其他程序也能读取该变量。
- **中断恢复**　若保存时意外中断，助手下次写入前会检查上次的写入结果。实例凭据和恢复记录由 Windows DPAPI 保护，保存在 `%LOCALAPPDATA%\CodexHelper`。
- **更新配置**　助手退出后不在后台同步。授权有效时，可在同一 Windows 用户下再次运行原文件，获取服务端当前的配置。

### 失败后如何处理

| 情况 | 操作 |
| --- | --- |
| 签名无效、授权过期或已绑定其他实例 | 从可信的服务商网站重新下载专属助手。 |
| 网络、安装或保存失败 | 排除问题后点击「重试」，从验权开始。若提示应用已预配，请注销 Windows 并重新登录后再运行。 |
| 配置已保存，但启动失败 | 在当前窗口点击「重试启动」，只重新请求 Windows 启动桌面端。 |
| 需要排查错误 | 点击「复制错误信息」，或查看 EXE 同目录下的同名 `.log` 文件。若助手窗口无法打开，请检查 Microsoft Edge WebView2 运行时。 |

## 2. 通用对接指南

接入方可以用任意后端语言实现下载和配置接口，两个接口可以部署在同一服务中。

| 服务 | 职责 | 接口约定 |
| --- | --- | --- |
| 下载服务 | 验证用户身份和密钥使用权限，签发短期授权并交付专属 EXE。 | 下载路径、登录方式和页面交互由接入方决定。 |
| 配置服务 | 绑定助手实例，复核授权并返回当前配置。 | 固定为 `POST <origin>/api/codex-helper/config`，按 `phase` 区分 `check` 和 `apply`。 |

`origin` 是助手请求配置的 HTTPS 源，例如 `https://config.example.com`。`url` 是桌面端访问推理 API 的基础地址，例如 `https://api.example.com/v1`。两者可以使用不同域名。

### 构建与校验模板

在 Windows 上安装 Rust MSVC 工具链、Visual Studio C++ 桌面开发工具和 Windows SDK 后，运行 `cargo test --locked` 执行单元测试。测试无需生产密钥。

1. **准备签名密钥。** 使用标准 Ed25519 库生成密钥对，私钥仅保存在签发端。将 32 字节原始公钥编码为标准 Base64，设置为本仓库的 GitHub Actions 变量或本地构建环境变量 `CODEX_HELPER_PUBLIC_KEY`。
2. **发布空白模板。** 推送与 `Cargo.toml` 版本匹配的 `vX.Y.Z` 标签。[发布工作流](.github/workflows/release.yml) 构建 `ChatGPTHelper-x64.exe` 和 `ChatGPTHelper-arm64.exe`，并用[清单脚本](scripts/manifest.py) 生成 `manifest.json`。同一签名方的多个站点可以共用模板。更换签名密钥对时需重新构建模板并更新清单摘要。
3. **校验清单。** 从可信构建任务的摘要中取得并固定 `CODEX_HELPER_MANIFEST_SHA256`，用它校验清单原始字节。确认 `version` 与目标版本一致，`ed25519_public_key` 与签发端公钥一致，且 `resource_version = 3`、`resource_id = 501`、`capacity = 4096`。
4. **校验模板。** 按 `assets[arch]` 核对文件名、大小、SHA-256 和 PE 架构。确认 `offset` 指向 PE 资源 `RT_RCDATA`（类型 10，ID 501）的起始字节，且整个资源位于文件内。偏移量从文件开头计算，随版本和架构变化。

将两个架构的模板和 `manifest.json` 放在 `dist/` 下，在仓库根目录用 PowerShell 运行 [`./scripts/test-resource.ps1`](scripts/test-resource.ps1)，验证资源格式、模板完整性和签名策略。

### 签发短期授权并写入 EXE

下载时，服务端校验用户、所选密钥、模型权限和目标推理地址，记录用户明确同意的权限范围。为每次下载生成独立的短期授权码 `grant`，将它与上述信息、配置源、助手版本、架构和到期时间关联。助手验签并校验授权码格式后，将授权码原样发回配置服务。

**统一使用第 3 版资源格式。** 空白资源以 `CODEX-HELPER-3\n` 开头，其余字节为零。校验空白模板和签发授权时必须使用相同的标记。仅在模板副本中写入以下 ASCII 字节序列。每个 `\n` 表示单个 LF（`0x0A`）。

```text
CODEX-HELPER-3\n<version>\n<arch>\n<mode>\n<origin>\n<grant>\n<signature>
```

| 字段 | 编码与约束 |
| --- | --- |
| `version`、`arch` | 与模板一致，例如 `1.0.0` 和 `x64`。版本不带 `v`，架构为 `x64` 或 `arm64`。 |
| `mode` | 签名策略。`ed25519` 验证资源签名，`ed25519+authenticode` 额外要求 Windows 验证整个 EXE 的签名。 |
| `origin` | 规范化的 HTTPS 源。域名小写，省略默认端口 `:443`，可带非默认端口。不含用户信息、路径、末尾斜杠、查询参数或片段。 |
| `grant` | `v1.<key_id>.<sealed>`。`key_id` 匹配 `[A-Za-z][A-Za-z0-9_-]{0,63}`，`sealed` 为 80 个无填充的 Base64URL 字符。请勿在授权码中放入 API 密钥。 |
| `signature` | 对从 `CODEX-HELPER-3` 首字节到 `grant` 末字节的内容做 Ed25519 签名。包含字段间的 LF，排除签名前的 LF。将 64 字节签名编码为 86 个无填充的 Base64URL 字符。 |

接入方可自行实现授权码的生成和验证。例如，用密码学安全随机数生成器产生 60 字节，编码为无填充的 Base64URL 即可得到 80 字符的 `sealed`。服务端可按完整 `grant` 的摘要查找授权记录，无需保存授权码原文。

以下 Go 示例展示签名和写入方式。`block` 是副本中从 `offset` 开始的 4096 字节切片。签名后不加换行，剩余空间全部填零，至少保留一个零字节。

```go
message := strings.Join([]string{"CODEX-HELPER-3", version, arch, mode, origin, grant}, "\n")
sig := ed25519.Sign(privateKey, []byte(message))
body := message + "\n" + base64.RawURLEncoding.EncodeToString(sig)
if len(body) >= len(block) {
    return errors.New("resource too large")
}
clear(block)
copy(block, body)
```

如果 `mode` 为 `ed25519+authenticode`，写入资源后还要对 EXE 做 Authenticode 签名、加盖时间戳并验签。可参考[签名脚本](scripts/sign.ps1)、[配置示例](scripts/signer.example.psd1)和[资源校验脚本](scripts/resource.ps1)。仅使用 `ed25519` 时，签名只覆盖资源内容，Windows 可能提示未知发布者。

完成所需签名并登记授权后，再返回文件。任一步失败都应停止交付。下载响应示例如下。

```http
HTTP/1.1 200 OK
Content-Type: application/octet-stream
Content-Disposition: attachment; filename="ChatGPTHelper.exe"
Cache-Control: private, no-store
```

### 实现配置接口

助手向 `<origin>/api/codex-helper/config` 分两个阶段发送 HTTPS POST 请求，先 `check`，再 `apply`。两个阶段使用相同的请求头，只有请求体中的 `phase` 不同。每次请求超时为 20 秒，助手不跟随重定向。

```http
POST /api/codex-helper/config HTTP/1.1
Host: config.example.com
Content-Type: application/json
Authorization: Bearer <grant>
X-Helper-Instance: <instance>
```

- `instance` 由助手为该授权随机生成，32 字节经无填充 Base64URL 编码后为 43 个字符。同一实例在两个阶段及重试时复用该值。
- `client_version` 为助手版本号，不带 `v` 前缀。`arch` 为 EXE 的构建架构，取 `x64` 或 `arm64`。
- 成功时返回 HTTP 200 和 JSON 对象，`success` 为 `true`，`data` 包含对应阶段的必填字段。响应使用 `Cache-Control: no-store`，日志中不要记录凭据或响应正文。

#### `check` 验证授权并绑定实例

```json
{"phase": "check", "client_version": "1.0.0", "arch": "x64"}
```

服务端核对授权的有效期、撤销状态、配置源、版本和架构，并检查关联密钥是否可用。首次成功时原子地绑定 `X-Helper-Instance` 的摘要，后续只接受同一实例，重试不延长有效期。

`expires_unix` 是授权到期时间，`server_unix` 是服务端当前时间，均为 Unix 秒级整数。此阶段不返回 API 密钥。

```json
{
  "success": true,
  "data": {
    "expires_unix": 1800003600,
    "server_unix": 1800000000
  }
}
```

#### `apply` 领取当前配置

```json
{"phase": "apply", "client_version": "1.0.0", "arch": "x64"}
```

桌面端就绪后，服务端须重新校验授权、实例绑定、密钥状态和模型权限，确认推理地址仍与签发时一致，再返回当前生效的配置。以下 `data` 字段均为必填，布尔值为 `false` 时也要返回。

```json
{
  "success": true,
  "data": {
    "url": "https://api.example.com/v1",
    "apikey": "sk-EXAMPLE-ONLY",
    "provider_id": "custom",
    "provider_name": "Example",
    "wire_api": "responses",
    "model": "gpt-6.3-astra",
    "reasoning_effort": "high",
    "remote_compaction": false,
    "full_access": false
  }
}
```

| 字段 | 约束 |
| --- | --- |
| `url` | 推理 API 的 HTTPS 基础地址，通常以 `/v1` 结尾。 |
| `apikey` | 可直接使用的完整密钥，含一个 `sk-` 前缀，不含回车、换行或空字节。 |
| `provider_id`、`provider_name` | 供应商标识和显示名称。标识非空，只含 ASCII 字母、数字、下划线或连字符。 |
| `wire_api` | 固定为 `"responses"`。 |
| `model`、`reasoning_effort` | 模型标识及其支持的推理强度，例如 `"high"`。 |
| `remote_compaction` | 是否启用远程压缩。为 `true` 时，`provider_name` 必须为 `"OpenAI"`。 |
| `full_access` | 是否启用完全访问并关闭操作审批。仅在用户明确授权且服务端允许时返回 `true`。 |

### 错误与重试

失败时返回非 2xx 状态码，错误码放在 JSON 顶层的 `code` 字段。例如，未完成 `check` 就请求 `apply` 时返回 HTTP 409。

```json
{"success": false, "code": "check_required", "message": "Conflict", "request_id": "req-example"}
```

| HTTP 状态 | 错误码或原因 | 助手行为 |
| --- | --- | --- |
| 400 | `invalid_request` | 请求格式错误，停止配置。 |
| 401 | `invalid_grant` | 授权或实例凭据无效，停止配置。 |
| 403 | `access_denied`、`target_changed` | 无访问权限或推理地址已变更，提示核对后重新下载。 |
| 409 | `check_required` | 若发生在 `apply`，补做一次 `check` 后重试一次 `apply`。 |
| 409 | `instance_conflict` | 授权已绑定其他实例，提示重新下载。 |
| 410 | `expired` | 授权已过期，提示重新下载。 |
| 429 / 5xx | 限流或服务暂不可用 | 与网络错误一样，最多尝试 3 次，默认依次等待 1 秒、2 秒。若 `Retry-After` 为整数秒，等待时间限制在 1～10 秒。 |
