<div align="center">

<img src="crates/tether-app/icons/icon.png" width="96" height="96" alt="Tether Icon" />

# Tether

**The Desktop Command Center for Multi-Agent AI Coding Workflows (macOS & Windows)**

Orchestrate tasks, live sessions, handoff notifications, and remote SSH workspaces across **Codex** and **Antigravity** — built with **Rust + Tauri v2 + React**.

<p>
  <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a>
</p>

<p>
  <a href="https://github.com/LittleHeroZZZX/Tether/releases/latest">
    <img src="https://img.shields.io/github/v/release/LittleHeroZZZX/Tether?style=flat-square&color=2563eb" alt="Latest Release" />
  </a>
  <img src="https://img.shields.io/badge/macOS-14%2B%20(Sonoma)-000000?style=flat-square&logo=apple&logoColor=white" alt="macOS 14+" />
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20(x64)-0078D6?style=flat-square&logo=windows&logoColor=white" alt="Windows 10/11" />
  <img src="https://img.shields.io/badge/Built%20with-Rust%20%2B%20Tauri%20v2-f97316?style=flat-square&logo=rust&logoColor=white" alt="Rust + Tauri v2" />
</p>

</div>

---

<p align="center">
  <img src="docs/assets/hero-board-en.png" alt="Tether Kanban Board" width="100%" />
</p>

## Why Tether?

Running multiple AI coding agents in parallel — across local repositories and remote GPU/SSH containers — quickly turns into window-juggling chaos: *Which agent is blocked waiting for approval? Which PR is ready for review? Which session belongs to which task?*

**Tether** sits quietly in your macOS menu bar (`🔔 Attention · ⚡ Running · ✅ In Review`) and acts as the single source of truth between you and your coding agents:

- **Never miss an agent handoff** — Native macOS notifications (`UNUserNotificationCenter`) with one-click window focus back to the exact Antigravity or Codex session.
- **Human-in-the-loop task lifecycle** — Agents automatically report progress, milestones, blockers, and extracted PR/doc URLs via Lifecycle Hooks & MCP, while **only you** mark a task `Done`.
- **Local & Remote SSH as first-class citizens** — A zero-dependency Python remote bridge and self-healing reverse Unix-socket tunnel make remote SSH workspaces feel identical to local ones.

---

## Feature Tour

### Kanban & Editorial List Views with Live Session Inspector

Switch effortlessly between a responsive Kanban board (with auto-collapsing empty lanes) and a split List + Inspector view in **Dark**, **Light**, or **System** appearance. Track **Milestones**, nested **Subtasks**, checklists, extracted URLs, and multi-session bindings per task.

<p align="center">
  <img src="docs/assets/list-inspector-en.png" alt="Tether List View and Task Inspector" width="100%" />
</p>

### Wild Sessions Discovery

Already started a conversation directly in Codex or Antigravity? Tether automatically discovers unbound ("wild") sessions across local and SSH workspaces so you can **Bind to Task** or **Convert to TODO** in one click.

<p align="center">
  <img src="docs/assets/wild-sessions-en.png" alt="Tether Wild Sessions Discovery" width="100%" />
</p>

### One-Click Hooks, MCP Server & Remote SSH Bridge

Tether safely backs up and merges lifecycle hooks into `~/.codex/hooks.json` and `~/.gemini/config/hooks.json`, registers its built-in `tether-mcp` server (`tether_get_session_context`, `tether_bind_session`, `tether_report_status`, `tether_list_todos`), and deploys/monitors SSH remote bridges automatically.

<p align="center">
  <img src="docs/assets/settings-integrations-en.png" alt="Tether Hooks, MCP, and SSH Remote Bridge Settings" width="100%" />
</p>

### Native macOS Craftsmanship

- **Apple Reminders Bidirectional Sync** — Map any Tether project 1:1 to an Apple Reminders list via native `EventKit`.
- **Global Quick Add (`⌘ ⇧ Space`)** — Capture a task or dispatch directly to an agent from anywhere.
- **Menu Bar Live Counters** — Always-visible status pill for Attention, Running, and In Review counts.
- **Smart Click-to-Jump** — Jump straight to the active agent window or extracted PR/preview link.
- **Bilingual UI** — Instant switching between English and 简体中文.

---

## Architecture

```mermaid
flowchart LR
    subgraph Agents["AI Coding Agents (Local & Remote SSH)"]
        AGY["Antigravity<br/>Hooks + MCP"]
        CDX["Codex<br/>Lifecycle Hooks + CLI"]
        SSH["Remote SSH Host<br/>tether-bridge.py + Reverse UDS Tunnel"]
    end

    subgraph Core["Tether.app (Rust + Tauri v2)"]
        IPC["Unix Domain Socket IPC<br/>+ tether-mcp / tether-ctl"]
        SM["Two-Layer State Machine<br/>(Session State ↔ Task Status)"]
        DB["SQLite (WAL)"]
        UI["React + Vite WebView<br/>(Main / Popover / QuickAdd)"]
    end

    subgraph macOS["Native macOS Integrations"]
        UN["UNUserNotificationCenter<br/>Click-to-Focus Alerts"]
        AX["Accessibility & Apple Events<br/>Window Focuser"]
        EK["EventKit<br/>Apple Reminders Sync"]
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

## Installation

> **Requirements:** macOS 14.0+ (**Apple Silicon `aarch64`** & **Intel `x86_64`**) or Windows 10 / 11 (**x64**).

### Windows (NSIS Installer)

Download and run `Tether_<version>_x64-setup.exe` from [**GitHub Releases**](https://github.com/LittleHeroZZZX/Tether/releases/latest). The installer sets up `Tether.exe`, the companion `tether.exe` CLI/MCP binary, Start Menu notifications, and automatic updates.

### macOS — Option 1: Homebrew Cask (Recommended)

Installs `/Applications/Tether.app`, clears macOS quarantine automatically, and links `tether`, `tether-ctl`, and `tether-mcp` onto your `PATH`:

```bash
brew install --cask LittleHeroZZZX/tap/tether
```

Upgrade anytime with:

```bash
brew upgrade --cask tether
```

### macOS — Option 2: Direct DMG Download

Download the installer matching your Mac from [**GitHub Releases**](https://github.com/LittleHeroZZZX/Tether/releases/latest):

| Architecture | Download File |
| --- | --- |
| **Apple Silicon** (M1 / M2 / M3 / M4) | `Tether_<version>_aarch64.dmg` |
| **Intel Mac** | `Tether_<version>_x86_64.dmg` |

Open the `.dmg` and drag **Tether.app** into **Applications**.

> **First-launch note (ad-hoc signed builds):** Releases are currently ad-hoc signed without an Apple Developer ID. If macOS Gatekeeper blocks a browser-downloaded DMG on first launch, run once:
>
> ```bash
> xattr -cr /Applications/Tether.app
> ```
>
> *(Homebrew Cask installations clear this automatically.)*

### In-App Auto-Updates

Tether checks for signed updates via **Tauri Updater** automatically on launch, and you can manually check anytime in **Settings → General → Software Update**.

---

## CLI & MCP Helpers

Tether bundles a unified companion binary inside `Tether.app/Contents/Helpers/` (`tether`, `tether-ctl`, `tether-mcp`):

```bash
tether --version               # Print Tether CLI version
tether --help                  # Show available commands
tether status                  # Inspect daemon & task/session summary
tether milestones --help       # Append or inspect task milestones from CLI
tether-mcp                     # Run stdio MCP server (auto-configured by Tether)
```

---

## Keyboard Shortcuts

| macOS | Windows | Action |
| --- | --- | --- |
| `⌘ ⇧ Space` | `Alt + Shift + Space` | Toggle global Quick Add window |
| `⌘ N` | `Ctrl + N` | Create new task |
| `⌘ F` | `Ctrl + F` | Focus task / milestone / session search |
| `⌘ + Click` | `Ctrl + Click` | Jump directly to a bound Antigravity / Codex window |

---

## Build from Source

Prerequisites: **Rust (stable)** and **Node.js 20+** (plus Xcode Command Line Tools on macOS, or MSVC Build Tools + WebView2 on Windows).

```bash
# macOS
git clone https://github.com/LittleHeroZZZX/Tether.git
cd Tether

make build      # Build frontend + Rust workspace
make test       # Run workspace unit & integration tests
make package    # Package Tether.app and install to /Applications/Tether.app
make dmg        # Build dist/Tether_<version>_<arch>.dmg + updater tarball
```

```powershell
# Windows (PowerShell)
./scripts/package_windows.ps1   # Builds frontend, tether.exe CLI, and NSIS installer in dist/
```

See [docs/RELEASING.md](docs/RELEASING.md) for the automated CI release pipeline and code-signing guide.
