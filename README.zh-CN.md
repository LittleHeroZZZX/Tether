<div align="center">

<img src="crates/tether-app/icons/icon.png" width="96" height="96" alt="Tether 图标" />

# Tether

**面向多 Agent 编程工作流的跨平台任务与会话中控台（macOS & Windows）**

统一编排 **Codex** 与 **Antigravity** 的任务状态、实时会话、原生通知交接与远程 SSH 工作区 —— 基于 **Rust + Tauri v2 + React** 构建。

<p>
  <a href="README.md">English</a> · <strong>简体中文</strong>
</p>

<p>
  <a href="https://github.com/LittleHeroZZZX/Tether/releases/latest">
    <img src="https://img.shields.io/github/v/release/LittleHeroZZZX/Tether?style=flat-square&color=2563eb" alt="最新版本" />
  </a>
  <img src="https://img.shields.io/badge/macOS-14%2B%20(Sonoma)-000000?style=flat-square&logo=apple&logoColor=white" alt="macOS 14+" />
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20(x64)-0078D6?style=flat-square&logo=windows&logoColor=white" alt="Windows 10/11" />
  <img src="https://img.shields.io/badge/技术栈-Rust%20%2B%20Tauri%20v2-f97316?style=flat-square&logo=rust&logoColor=white" alt="Rust + Tauri v2" />
</p>

</div>

---

<p align="center">
  <img src="docs/assets/hero-board-zh.png" alt="Tether 看板视图" width="100%" />
</p>

## 为什么做 Tether？

当你同时在本地仓库与多台远程 GPU / SSH 开发机上并行跑多个 AI 编程 Agent 时，窗口切换很快就会失控：*哪个 Agent 卡在权限确认？哪个任务已经产出 PR 等你验收？这个终端会话对应哪条需求？*

**Tether** 常驻于 macOS 菜单栏（`🔔 待介入 · ⚡ 执行中 · ✅ 待验收`），充当你与所有编程 Agent 之间的统一中控台：

- **不错过任何关键交接** —— 通过 macOS 原生通知中心（`UNUserNotificationCenter`）实时提醒，点击即可一键聚焦跳回对应的 Antigravity 或 Codex 窗口。
- **双层状态机 + 人工验收兜底** —— Agent 通过生命周期 Hooks 与 MCP 自动汇报进度、进展纪要（Milestones）、阻塞原因以及 PR/文档链接；而最终 `已完成 (Done)` **仅由你手动确认**。
- **本地与远程 SSH 体验一致** —— 内置零依赖 Python 远程桥接脚本与自愈反向 Unix Socket 隧道，远程开发机上的会话和本地一样丝滑发现与同步。

---

## 核心特性一览

### 看板与列表双视图 + 任务详情检视器

支持在自适应看板（自动折叠空泳道）与「列表 + 右侧分栏详情」之间无缝切换，内置**深色 / 浅色 / 跟随系统**主题。每条任务可集中管理**进展纪要（Milestones）**、**子任务层级**、检查清单、自动提取的 PR / 文档链接以及多会话绑定。

<p align="center">
  <img src="docs/assets/list-inspector-zh.png" alt="Tether 列表视图与分栏详情" width="100%" />
</p>

### 野生会话（Wild Sessions）自动发现

已经在 Codex 或 Antigravity 里直接开聊了？Tether 会自动扫描本地和远程 SSH 中尚未绑定的活跃会话，支持一键**关联到已有任务**或**转为新待办**。

<p align="center">
  <img src="docs/assets/wild-sessions-zh.png" alt="Tether 野生会话自动发现" width="100%" />
</p>

### 一键配置 Hooks、MCP 服务与 SSH 远程桥接

自动备份并无损合并 `~/.codex/hooks.json` 与 `~/.gemini/config/hooks.json`，一键接入内置 `tether-mcp` 工具（`tether_get_session_context`、`tether_bind_session`、`tether_report_status`、`tether_list_todos`），并在设置页直观管理每台 SSH 远程主机的桥接脚本与隧道状态。

<p align="center">
  <img src="docs/assets/settings-integrations-zh.png" alt="Tether Hooks、MCP 与 SSH 远程桥接设置" width="100%" />
</p>

### 原生 macOS 深度集成

- **Apple 提醒事项双向同步** —— 基于原生 `EventKit`，可将任意项目与 Apple Reminders 列表 1:1 映射双向同步。
- **全局快速录入（`⌘ ⇧ Space`）** —— 在任意应用内随时呼出，一键创建待办或直接派发给 Agent。
- **菜单栏实时计数** —— 一眼掌握待介入、执行中、待验收任务数量。
- **快捷聚焦跳转** —— 支持 `⌘ + Click` 直接切回关联的 Antigravity / Codex 会话窗口。
- **原生中英文双语** —— 界面与通知支持简体中文与 English 实时切换。

---

## 系统架构

```mermaid
flowchart LR
    subgraph Agents["AI 编程 Agent（本地与远程 SSH）"]
        AGY["Antigravity<br/>Hooks + MCP"]
        CDX["Codex<br/>Lifecycle Hooks + CLI"]
        SSH["远程 SSH 主机<br/>tether-bridge.py + 反向 UDS 隧道"]
    end

    subgraph Core["Tether.app（Rust + Tauri v2）"]
        IPC["Unix Domain Socket IPC<br/>+ tether-mcp / tether-ctl"]
        SM["双层状态机<br/>（会话态 ↔ 任务态聚合）"]
        DB["SQLite (WAL)"]
        UI["React + Vite WebView<br/>（主窗口 / 菜单栏弹窗 / 快速录入）"]
    end

    subgraph macOS["macOS 原生能力"]
        UN["UNUserNotificationCenter<br/>原生通知与点击跳转"]
        AX["辅助功能 & Apple Events<br/>窗口精准聚焦"]
        EK["EventKit<br/>Apple 提醒事项双向同步"]
    end

    AGY --> IPC
    CDX --> IPC
    SSH --> IPC
    IPC --> SM
    SM <--> DB
    SM <--> UI
    SM --> UN
    SM --> AX
    SM <--> EK
```

---

## 安装指南

> **系统要求：** macOS 14.0+（**Apple Silicon `aarch64`** 与 **Intel `x86_64`**）或 Windows 10 / 11（**x64**）。

### Windows（NSIS 安装包）

前往 [**GitHub Releases**](https://github.com/LittleHeroZZZX/Tether/releases/latest) 下载并运行 `Tether_<version>_x64-setup.exe`。安装程序会自动部署 `Tether.exe`、配套的 `tether.exe` CLI/MCP 工具、原生通知与自动更新能力。

### macOS 方式一：Homebrew Cask（推荐）

一行命令安装 `/Applications/Tether.app`，自动处理 macOS 隔离属性，并将 `tether`、`tether-ctl`、`tether-mcp` 自动软链进 `PATH`：

```bash
brew install --cask LittleHeroZZZX/tap/tether
```

后续升级：

```bash
brew upgrade --cask tether
```

### macOS 方式二：直接下载 DMG 安装包

前往 [**GitHub Releases**](https://github.com/LittleHeroZZZX/Tether/releases/latest) 下载对应芯片架构的安装包：

| 芯片架构 | 下载文件 |
| --- | --- |
| **Apple Silicon** (M1 / M2 / M3 / M4) | `Tether_<version>_aarch64.dmg` |
| **Intel Mac** | `Tether_<version>_x86_64.dmg` |

打开 `.dmg` 后将 **Tether.app** 拖入 **Applications（应用程序）** 文件夹即可。

> **首次打开提示（无 Apple Developer 证书签名）：** 当前公开构建采用 Ad-hoc 签名。通过浏览器直接下载 DMG 时，若 macOS Gatekeeper 提示“无法验证开发者”或“已损坏”，在终端执行一次以下命令即可正常打开：
>
> ```bash
> xattr -cr /Applications/Tether.app
> ```
>
> *（使用 Homebrew Cask 安装会自动清除该标记，无需手动操作。）*

### 应用内自动更新

Tether 内置基于 **Tauri Updater** 的签名自动更新：启动后自动静默检查新版本，也可在 **设置 → 通用 → 软件更新** 中随时手动检查并一键下载重启。

---

## CLI 与 MCP 工具

`Tether.app/Contents/Helpers/` 内置统一命令行与 MCP 服务入口（`tether`、`tether-ctl`、`tether-mcp`）：

```bash
tether --version               # 查看当前 CLI 版本
tether --help                  # 查看全部子命令说明
tether status                  # 查看后台状态与任务/会话汇总
tether milestones --help       # 通过命令行记录或查看任务进展纪要
tether-mcp                     # 启动 stdio MCP Server（由 Tether 自动配置）
```

---

## 常用快捷键

| macOS | Windows | 功能 |
| --- | --- | --- |
| `⌘ ⇧ Space` | `Alt + Shift + Space` | 全局呼出「快速录入」悬浮窗 |
| `⌘ N` | `Ctrl + N` | 新建任务 |
| `⌘ F` | `Ctrl + F` | 聚焦搜索任务、进展纪要、标签与会话 |
| `⌘ + Click` | `Ctrl + Click` | 快速聚焦跳转到关联的 Antigravity / Codex 窗口 |

---

## 从源码构建

前置依赖：**Rust (stable)**、**Node.js 20+**（macOS 需 Xcode Command Line Tools；Windows 需 MSVC Build Tools 与 WebView2）。

```bash
# macOS
git clone https://github.com/LittleHeroZZZX/Tether.git
cd Tether

make build      # 编译前端 + Rust Workspace
make test       # 运行全量单元测试与集成测试
make package    # 打包 Tether.app 并安装到 /Applications/Tether.app
make dmg        # 本地构建 dist/Tether_<version>_<arch>.dmg 与更新包
```

```powershell
# Windows (PowerShell)
./scripts/package_windows.ps1   # 构建前端、tether.exe CLI 及 dist/ 下的 NSIS 安装包
```

线上自动发版流程与未来接入 Apple Developer ID 签名/公证说明见 [docs/RELEASING.md](docs/RELEASING.md)。
