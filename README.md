# ChatGPT 配置助手

ChatGPT 配置助手为 Windows（x64、arm64）上的 ChatGPT 桌面端配置本地编程功能。助手会检测并按需安装桌面端，保存配置后启动应用，无需手动复制 API 密钥或编辑配置文件。

使用 new-api 的用户可从[设置引导下载专属助手](#从下载到启动)。站点管理员请看[如何启用一键下载](#在-new-api-启用一键下载)，其他后端可参考[通用对接指南](#2-通用对接指南)。

## 1. 完整功能流程

### 从下载到启动

在要使用 ChatGPT 的 Windows 电脑上登录 new-api，打开控制台「概览」（`/dashboard/overview`），在设置引导中点击 **「一键傻瓜包」**。无需先创建或选择 API 密钥。引导收起时也能直接下载，展开后可以看到站点的默认模型。

下载完成后，双击 `ChatGPTHelper.exe`。**请勿转发专属 EXE。** 文件包含可领取配置的短期授权码，不含 API 密钥。GitHub Release 中的两个 EXE 是空白模板，不能直接用于配置。

| 阶段 | 会发生什么 |
| --- | --- |
| 1. 下载专属助手 | 浏览器自动识别 x64 或 arm64，无法判断时使用 x64。new-api 核对推理地址、分组和模型权限，在模板副本中写入授权。服务端优先复用可用密钥，找不到时自动创建。一键下载不会授予完全访问权限。 |
| 2. 验证授权 | 助手先检查本机授权信息（若策略要求则验证 Windows Authenticode 签名），再向 new-api 发送 `check`。服务端检查授权和密钥，首次通过时将授权绑定到本机实例。此时不返回密钥。验证失败会停止，不安装桌面端，也不改写编程配置。 |
| 3. 准备桌面端 | 助手检查应用身份、版本和启动入口。已安装且符合要求时跳过安装。未安装时默认先查找离线包，站点也可在构建模板时选择优先使用 Microsoft Store。 |
| 4. 领取配置 | 桌面端就绪后，助手发送 `apply`。new-api 再次核对授权、实例、密钥和模型权限，确认推理地址与签发时一致后，才返回 API 密钥和当前配置。 |
| 5. 备份并保存 | 如需修改已有的 `config.toml`，助手会先[备份原文件](#配置备份与还原)。密钥保存在 Windows 用户环境变量中，配置文件通过 `env_key` 引用变量名，同时记录推理地址、供应商、默认模型和推理强度。 |
| 6. 启动桌面端 | 助手检查桌面快捷方式，再请求 Windows 启动 ChatGPT。若桌面端已在运行，请从系统托盘完全退出后重新打开以加载配置。 |

### 再次运行与重新下载

**每次下载都会签发新授权，API 密钥可以复用。** 授权默认自签发起有效 1 小时，具体时长由站点设置。授权过期不会停用 API 密钥。

- **更新本机配置**　助手退出后不会在后台同步。授权有效时，可在同一台电脑上用同一 Windows 账户重新运行原文件。重试不会延长授权。授权过期或更换电脑时，请回到设置引导重新下载。
- **复用已有密钥**　new-api 优先选择你名下与站点设置同名、同组的最新可用密钥。密钥须已启用、未过期、额度未耗尽，并允许当前 IP 和默认模型。复用不占新名额，也不会重置额度或有效期。
- **新建密钥**　找不到可用密钥时，new-api 才会检查密钥数量上限并按站点设置创建密钥。新密钥和授权会一起保存，成功后才返回文件。因此即使取消保存或下载中断，新密钥也可能已出现在「API 密钥」页（`/keys`）。
- **停用密钥**　可在「API 密钥」页禁用或删除密钥。操作前请确认是否有其他客户端在使用同一密钥。

### 安装与本机配置

- **安装条件**　桌面端最低版本为 `26.1218.0.0`。已安装的版本过低时，请先更新。首次安装需要联网，只有离线安装脚本会请求管理员权限。
- **离线包首选来源**　助手采用 [GetStoreApp 的微软接口查询方式](https://github.com/Gaoyifei1011/GetStoreApp/blob/main/GetStoreApp/Helpers/Store/QueryLinksHelper.cs)，无需安装 GetStoreApp。先从微软商品目录查询 `9PLM9XGG6VKS`，再通过 Windows Update 获取对应架构的 Retail 版 MSIX、文件大小、SHA-256 和临时下载链接。此过程不依赖商店下载队列，也不访问 OpenAI 下载站。
- **下载重试和续传**　单次读取超时为 20 秒。临时网络故障时，每条线路最多下载 3 次。尚未收到数据时会重新请求，已有部分内容时只在服务器确认强 ETag、字节范围和长度一致时续传。续传仅限本次安装，退出后不保留临时文件。
- **备用下载站**　微软查包失败、未找到匹配的链接或网络重试耗尽时，助手才向 [rg-adguard](https://store.rg-adguard.net/) 查询同一商品的 Retail 版链接。查询不携带助手授权、API 密钥或浏览器 Cookie。切换后从头下载。两种方式最终都从微软文件服务器取包，若该服务器无法访问，备用站也可能失败。
- **安装包校验**　微软文件服务有时会返回 HTTP 链接。只有通过微软 HTTPS 接口取得对应文件的 SHA-256 时，助手才允许使用 HTTP，并在安装前核对文件大小和摘要。若备用链接缺少匹配的摘要，助手会先尝试向微软文件服务补查，无法确认时只尝试 HTTPS。所有安装包均须通过 Windows 数字签名、发布者、应用身份、架构和版本检查。
- **安装与许可**　默认使用 `Add-AppxPackage` 为运行安装命令的 Windows 账户安装，许可由 Windows 检查。请使用当前用户授权，避免装到其他管理员账户。助手不会联网下载许可证。若需为本机预配应用，可将已有的 `ChatGPT-License.xml` 放在助手 EXE 同目录。只有与内置 SHA-256 匹配的文件才会交给 `Add-AppxProvisionedPackage`。
- **备用安装方式**　默认两条离线线路均不可用后，助手会复查安装状态，确认仍未安装才尝试 WinGet。每次运行最多在离线包和 Microsoft Store 之间切换一次。取消授权、安装包校验失败、部署失败或商店长时间无进度时会停止，避免重复安装。
- **查看进度**　窗口显示总体进度和安装用时。商店安装时显示 WinGet 返回的阶段或任务百分比。离线安装时显示查包轮次、线路切换、下载量、续传、摘要与签名检查、Windows 部署等阶段。
- **配置位置**　默认写入 `%USERPROFILE%\.codex\config.toml`。若设置了 `CODEX_HOME`，该值须为绝对路径，助手会使用该目录下的 `config.toml`。
- **应用语言**　助手安装或重装 ChatGPT 时，使用桌面端的「自动检测」。若上次安装在 `config.toml` 中留下了 `desktop.localeOverride`，助手会在备份后移除该项。若运行助手时 ChatGPT 已安装，则保留当前语言。可在 ChatGPT 的「设置 → 通用 → 应用语言」中手动选择语言或恢复自动检测。
- **桌面快捷方式**　配置保存后，助手会在当前用户的 Windows 桌面创建 `ChatGPT.lnk`，指向已验证的 ChatGPT 应用。若已有同名文件则保留。删除后再次运行助手可以补建。创建失败不影响启动。
- **保留已有设置**　助手会更新自己创建且未被手动修改的供应商条目。遇到同名自定义条目时，会另建带数字后缀的条目。
- **本机凭据**　助手为密钥分配以 `CODEX_HELPER_API_KEY_` 开头的用户环境变量。同一用户运行的其他程序也能读取该变量。
- **中断恢复**　若保存时意外中断，助手下次写入前会检查上次的写入结果。实例凭据和恢复记录由 Windows DPAPI 保护，保存在 `%LOCALAPPDATA%\CodexHelper`。

### 备用下载站要求验证时

1. 点击「复制 ID 并打开验证页」，在系统浏览器中完成网站要求的验证。助手不会读取浏览器会话。
2. 在网页选择 `ProductId`，粘贴 `9PLM9XGG6VKS`，选择 `Retail` 并查询。找到与助手提示架构相同的最新 `OpenAI.Codex_<版本>_x64__2p2nqsd0c76g0.msix` 或 `arm64` 包。
3. 右键复制该文件的**链接地址**，回到助手粘贴并点击「继续下载」。助手只接受微软 `dl.delivery.mp.microsoft.com` 及其子域名下的文件链接，并按上述规则检查下载协议与安装包。请勿提交网页地址、Cookie 或登录凭据。

点击「跳过备用站」或等待 5 分钟，助手会结束本次备用站查询。如果还没尝试过 Microsoft Store，会复查安装状态后按原顺序继续。

### 配置备份与还原

每次修改已有的 `config.toml` 前，助手都会将原文件完整保存到同目录的 `backups` 子目录。**备份失败会停止本次写入，保留原配置。** 首次创建文件或配置内容没有变化时，不生成备份。

- **备份位置**　默认是 `%USERPROFILE%\.codex\backups`。如果设置了 `CODEX_HOME`，则使用 `%CODEX_HOME%\backups`。助手会自动创建该目录。请勿将它设为符号链接或目录联接。
- **文件名称**　例如 `config.toml.20261226-143015.aB3dE6.bak`，其中 `20261226-143015` 为本地日期和时间，随机后缀用于区分同一秒内的多次备份。助手不会覆盖历史备份。
- **手动还原**　退出 ChatGPT 桌面端和正在使用该配置的 Codex 进程。先将现有 `config.toml` 改名留存，再把所选备份复制到上一级配置目录，将副本改名为 `config.toml`，最后重新启动应用。

备份是原配置的明文副本，可能含有敏感信息，请勿转发。还原文件不会恢复 Windows 环境变量。如果原配置通过 `env_key` 引用密钥，请确认对应变量仍然可用。

### 失败后如何处理

| 情况 | 操作 |
| --- | --- |
| 找不到「一键傻瓜包」 | 确认已登录并打开「概览」的设置引导。若仍未显示，请联系管理员确认已[启用一键下载](#在-new-api-启用一键下载)。「API 密钥」页只用于管理密钥。 |
| 提示密钥数量已达上限 | 在「API 密钥」页确认哪些密钥已不再使用，删除后再下载。仅禁用密钥不会腾出名额。 |
| 下载被拒绝或提示检查分组和模型 | 刷新「概览」后重试。若仍失败，请管理员确认你的账号有权使用指定分组，且该分组支持默认模型。 |
| 提示「请从密钥列表重新下载」、授权过期或已绑定其他实例 | 回到原站点的「概览 → 设置引导」，重新点击「一键傻瓜包」。若安装期间授权到期，新助手会重新检测已安装的桌面端。 |
| 运行时提示授权被拒绝 | 确认关联密钥仍有效，且允许当前 IP 和默认模型。若站点更改了推理地址，请重新下载。 |
| 离线包下载失败 | 将[诊断脚本](scripts/offline-diagnostics.ps1)和[微软查询脚本](scripts/store-catalog.ps1)复制到故障电脑的同一目录，在该目录运行 `powershell.exe -NoProfile -File .\offline-diagnostics.ps1`。如果安装时使用了其他管理员账户，请在该账户下也测一次。 |
| 商店长时间没有新进度 | 等待 30 秒后，点击提示中带下划线的「Microsoft Store」即可查看下载队列。连续 5 分钟没有新进度时，助手会结束本次 WinGet 命令并复查应用。Windows 仍可能在后台安装，请确认队列状态后再重试。 |
| 网络、安装或保存失败 | 排除问题后点击「重试」，从验权开始。若提示应用已预配，请注销 Windows 并重新登录后再运行。 |
| 桌面上没有快捷方式 | 从开始菜单打开 ChatGPT。确认桌面目录可写，再运行助手补建快捷方式。日志会记录创建结果。 |
| 配置已保存，但启动失败 | 在当前窗口点击「重试启动」，只重新请求 Windows 启动桌面端。 |
| 需要排查错误 | 点击「复制错误信息」，或查看 EXE 同目录下的同名 `.log` 文件。若助手窗口无法打开，请检查 Microsoft Edge WebView2 运行时。 |

离线下载诊断使用与助手相同的微软查包流程，检查文件服务器的 DNS、代理和对应架构安装包的前 1 MiB。诊断仅测试主线路，不触发备用站验证。可在命令末尾加一个选项进一步排查。测试不会保存安装包、安装应用或修改网络设置。

- **`-Routes`**　直连时使用系统自带的 curl，分别对下载站解析出的 IPv4 和 IPv6 地址测试两轮。每轮请求安装包的前 1 KiB。若同一编号反复超时而其他编号正常，可换用手机热点做对照。编号只在当次测试中有效。使用代理时跳过此测试。
- **`-Full`**　若抽样正常但下载中途停住，可测试完整传输并比对 SHA-256，约消耗 0.8 GiB 流量。

安装期间，助手每 15 秒在日志中记录子进程耗时、距上次进度的时间和输出字节数，结束后记录退出码。排查时请提供同一次运行从“启动配置助手”开始的记录。若使用旧版助手，可在出现问题的 Windows 用户下运行 [商店诊断脚本](scripts/store-diagnostics.ps1)，查看进程、服务状态和最近 24 小时内最后一次相关 WinGet 安装的摘要。脚本只读取本机信息，无需管理员权限。

### 在 new-api 启用一键下载

new-api 已实现下载签发和配置接口。超级管理员在「系统设置 → 运维 → ChatGPT 配置助手」（`/system-settings/operations/codex-helper`）完成以下设置。

1. **配置服务地址。** 首次部署时保持「启用 Windows 助手下载」关闭。在「配置服务地址」填入 `https://gateway.example.com` 这样的 HTTPS 源，不带路径或末尾斜杠。保存后 new-api 会生成授权加密密钥。迁移已有部署时，请在保存前通过「密钥导入、缓存与代码签名」导入原值。
2. **准备 Windows 模板。** 可直接使用公开 Release，或按需[Fork 本仓库自行构建](#fork-仓库并配置构建变量)（不再需要配置 `CODEX_HELPER_PUBLIC_KEY`）。[手动构建](#手动构建)时勾选「按 Cargo.toml 版本创建标签并发布 GitHub Release」，或[推送版本标签](#推送版本标签自动发布)。确保 new-api 能从同一公开 Release 下载 `manifest.json`、`ChatGPTHelper-x64.exe` 和 `ChatGPTHelper-arm64.exe`。仅生成 Actions 构建产物无法启用下载。
3. **设置推理地址和模型。** API URL 和「API 地址白名单」都留空时，默认使用配置服务地址下的 `/v1`。如使用其他地址，请同时填写 API URL 和白名单，系统会自动补齐 `/v1`。设置供应商、默认模型和推理强度，并确认目标用户能在所选分组调用该模型。
4. **配置「一键傻瓜包」。** 勾选在设置引导中显示入口。密钥名称默认为 `Codex Helper`，分组默认跟随用户所在分组。密钥消费上限（美元）留空表示不单独限制额度，密钥有效期填 `0` 表示永不过期。这两项只对新建密钥生效。「授权有效期（秒）」控制每份 EXE 领取配置的期限。
5. **启用并验证。** 在「GitHub 发布仓库」填写模板所在的 `owner/codex-helper`，勾选「启用 Windows 助手下载」并保存。new-api 会自动获取清单摘要，校验两个架构的模板。校验失败会保留原配置。确认页面显示当前生效版本后，用目标用户账号回到[设置引导](#从下载到启动)验证下载。

用户下载时使用上次保存成功的模板版本。发布新版后，若「模板版本」留空，点击「保存并检查更新」即可获取最新正式版。若已指定版本（如 `v1.0.4`），请先更新版本号再保存。

排查下载问题时，可以按顺序检查两个接口。

- `GET /api/status` 返回的 `data.codex_helper.quick_setup` 为 `true` 时，设置引导才会显示下载按钮。
- `POST /api/user/codex-helper/download` 使用当前登录用户的身份。浏览器提交 `quick_setup: true`、识别出的 `arch` 和站点提供的 `url`。一键下载不允许指定 `token_id` 或请求 `allow_full_access: true`。即使复用了已有密钥，`apply` 返回的 `full_access` 也为 `false`。

## 2. 通用对接指南

使用 new-api 时，只需按[上节](#在-new-api-启用一键下载)配置站点并准备模板。自行接入时，可用任意后端语言实现下列两个接口，也可将它们部署在同一服务中。

| 服务 | 职责 | 接口约定 |
| --- | --- | --- |
| 下载服务 | 验证用户身份和密钥使用权限，签发短期授权并交付专属 EXE。 | 下载路径、登录方式和页面交互由接入方决定。 |
| 配置服务 | 绑定助手实例，复核授权并返回当前配置。 | 固定为 `POST <origin>/api/codex-helper/config`，按 `phase` 区分 `check` 和 `apply`。 |

`origin` 是助手请求配置的 HTTPS 源，例如 `https://config.example.com`。`url` 是桌面端访问推理 API 的基础地址，例如 `https://api.example.com/v1`。两者可以使用不同域名。

### Fork 仓库并配置构建变量

如需自建模板或自定义桌面端安装顺序，可以 Fork 本仓库并通过 GitHub Actions 构建。构建模板无需配置 Ed25519 公钥。

1. **创建 Fork。** 在 GitHub 仓库页面点击 [Fork](https://docs.github.com/en/pull-requests/how-tos/work-with-forks/fork-a-repo)，选择自己的账号或组织，点击 **Create fork**。打开新仓库的 **Actions** 页面，如有提示，先启用工作流。
2. **按需配置仓库变量。** 若需更改默认安装顺序，可在 Fork 中依次打开 **Settings → Secrets and variables → Actions → Variables → New repository variable**，设置可选变量 `CODEX_HELPER_INSTALL_PRIORITY`（`offline` 或 `online`）。[发布工作流](.github/workflows/release.yml) 会读取该[仓库变量](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-variables#creating-configuration-variables-for-a-repository)。

### 选择桌面端安装顺序

在 **Actions → Windows templates → Run workflow** 中，通过「桌面端安装顺序」下拉框（参数名 `install_priority`）选择 `offline` 或 `online`。保持默认值即可优先使用离线包。

| 选项 | 首选方式 | 何时切换 |
| --- | --- | --- |
| `offline`（默认） | 通过微软接口查包并下载 MSIX，需要管理员授权 | 微软查包或下载失败后再查询 rg-adguard。两条离线线路都不可用时，改用 WinGet 从 Microsoft Store 安装。 |
| `online` | 使用 WinGet 从 Microsoft Store 安装 | 未找到 WinGet，或 WinGet 已退出并报告指定的网络或商店源错误时，改用离线包，仍先查微软接口，再查 rg-adguard。 |

手动构建以本次下拉框选择为准。推送版本标签和 Pull Request 构建读取可选的仓库变量 `CODEX_HELPER_INSTALL_PRIORITY`，值为 `offline` 或 `online`，未设置时默认为 `offline`。本地构建也可以设置同名环境变量，例如在 PowerShell 中运行 `$env:CODEX_HELPER_INSTALL_PRIORITY = 'online'` 后再构建。

安装顺序会写入本次构建的 x64 和 arm64 模板，可在工作流运行摘要中核对。修改设置只影响之后构建的模板，已下载的助手保持原有顺序。

### 手动构建

**保存变量不会自动触发构建。** 在自己的 Fork 中打开 **Actions → Windows templates → Run workflow**，选择要构建的分支。

- **只构建（默认）**　直接点击 **Run workflow**，无需创建标签。验证通过后，在本次运行的 **Artifacts** 中下载 `windows-templates`，解压后可得到 `ChatGPTHelper-x64.exe`、`ChatGPTHelper-arm64.exe` 和 `manifest.json`。
- **同时发布**　如果下载服务从 GitHub Releases 拉取模板，勾选 **按 Cargo.toml 版本创建标签并发布 GitHub Release**，再点击 **Run workflow**。工作流会在本次构建的提交上创建版本标签（例如 `v1.0.9`），并将上述三个文件发布到 **Releases**。请使用尚未发布的版本号，工作流不会移动已有标签或覆盖已有 Release。

### 推送版本标签自动发布

也可以直接推送标签。克隆自己的 Fork，确认 `origin` 指向该仓库。在要发布的提交上创建并推送新标签，标签必须是 `v` 加上 `Cargo.toml` 中的版本号。例如，版本为 `1.0.9` 且该标签尚未使用时，运行以下命令。

```sh
git tag v1.0.9
git push origin refs/tags/v1.0.9
```

在 Fork 的 **Actions → Windows templates** 查看构建进度。成功后，从该仓库的 **Releases** 下载同一版本的两个 EXE 和 [清单脚本](scripts/manifest.py) 生成的 `manifest.json`。Pull Request 构建仅用于验证，不发布正式模板。

多个站点可以共用同一批模板。发布新版本时，请递增版本号并同步更新 `Cargo.lock`，提交后用上述任一方式发布新版本，再更新签发端的清单摘要。new-api 会在启用下载并保存设置时自动完成清单和模板校验，无需手动填写摘要。

### 校验模板

1. **校验清单。** 从生成这批文件的工作流运行摘要中取得并固定 `CODEX_HELPER_MANIFEST_SHA256`，用它校验清单原始字节。确认 `version` 与目标版本一致，且 `resource_version = 3`、`resource_id = 501`、`capacity = 4096`。
2. **校验模板。** 按 `assets[arch]` 核对文件名、大小、SHA-256 和 PE 架构。确认 `offset` 指向 PE 资源 `RT_RCDATA`（类型 10，ID 501）的起始字节，且整个资源位于文件内。偏移量从文件开头计算，随版本和架构变化。

将两个架构的模板和 `manifest.json` 放在 `dist/` 下，在仓库根目录用 PowerShell 运行 [`./scripts/test-resource.ps1`](scripts/test-resource.ps1)，验证资源格式、模板完整性和签名策略。

如需本地测试，在 Windows 上安装 Rust MSVC 工具链、Visual Studio C++ 桌面开发工具和 Windows SDK 后，运行 `cargo test --locked`。

### 签发短期授权并写入 EXE

下载时，服务端校验用户、所选密钥、模型权限和目标推理地址，记录用户明确同意的权限范围。为每次下载生成独立的短期授权码 `grant`，将它与上述信息、配置源、助手版本、架构和到期时间关联。助手校验资源与授权码格式（若策略要求还会校验 Windows 代码签名）后，将授权码原样发回配置服务。

**统一使用第 3 版资源格式。** 空白资源以 `CODEX-HELPER-3\n` 开头，其余字节为零。校验空白模板和签发授权时必须使用相同的标记。仅在模板副本中写入以下 ASCII 字节序列。每个 `\n` 表示单个 LF（`0x0A`）。

```text
CODEX-HELPER-3\n<version>\n<arch>\n<mode>\n<origin>\n<grant>
```

| 字段 | 编码与约束 |
| --- | --- |
| `version`、`arch` | 与模板一致，例如 `1.0.9` 和 `x64`。版本不带 `v`，架构为 `x64` 或 `arm64`。 |
| `mode` | 代码签名策略。`none` 不要求额外的 EXE 签名，`authenticode` 要求 Windows 验证整个 EXE 的 Authenticode 签名。为兼容既有签发端，助手仍接受 `ed25519`（等同于 `none`）、`ed25519+authenticode`（等同于 `authenticode`）以及末尾可选的第 7 行旧版签名字段，但不再执行 Ed25519 验签。 |
| `origin` | 规范化的 HTTPS 源。域名小写，省略默认端口 `:443`，可带非默认端口。不含用户信息、路径、末尾斜杠、查询参数或片段。 |
| `grant` | `v1.<key_id>.<sealed>`。`key_id` 匹配 `[A-Za-z][A-Za-z0-9_-]{0,63}`，`sealed` 为 80 个无填充的 Base64URL 字符。请勿在授权码中放入 API 密钥。 |

接入方可自行实现授权码的生成和验证。例如，用密码学安全随机数生成器产生 60 字节，编码为无填充的 Base64URL 即可得到 80 字符的 `sealed`。服务端可按完整 `grant` 的摘要查找授权记录，无需保存授权码原文。

以下 Go 示例展示写入方式。`block` 是副本中从 `offset` 开始的 4096 字节切片。末尾不加换行，剩余空间全部填零，至少保留一个零字节。

```go
body := strings.Join([]string{"CODEX-HELPER-3", version, arch, mode, origin, grant}, "\n")
if len(body) >= len(block) {
    return errors.New("resource too large")
}
clear(block)
copy(block, body)
```

如果 `mode` 为 `authenticode`（或兼容值 `ed25519+authenticode`），写入资源后还要对 EXE 做 Authenticode 签名、加盖时间戳并验签。可参考[签名脚本](scripts/sign.ps1)、[配置示例](scripts/signer.example.psd1)和[资源校验脚本](scripts/resource.ps1)。使用 `none` 时不附加 Windows 代码签名，Windows 可能提示未知发布者。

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
{"phase": "check", "client_version": "1.0.9", "arch": "x64"}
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
{"phase": "apply", "client_version": "1.0.9", "arch": "x64"}
```

桌面端就绪后，服务端须重新校验授权、实例绑定、密钥状态和模型权限，确认推理地址仍与签发时一致，再返回当前生效的配置。除 `supports_websockets` 外，以下 `data` 字段均为必填。布尔值为 `false` 时也要返回。

```json
{
  "success": true,
  "data": {
    "url": "https://api.example.com/v1",
    "apikey": "sk-EXAMPLE-ONLY",
    "provider_id": "custom",
    "provider_name": "Example",
    "wire_api": "responses",
    "supports_websockets": false,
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
| `supports_websockets` | 是否允许客户端通过 WebSocket 连接网关。省略时默认关闭，传 `true` 可开启。助手将该值写入 `config.toml` 的对应供应商配置。 |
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
