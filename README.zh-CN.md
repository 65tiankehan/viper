<div align="center">

<img src="media/portwatch/banner.jpg" alt="VIper Framework — 开源 GTA 6 (GTA VI) PC 模组加载器、修改器与 Rust SDK" width="100%" />

# VIper Framework：开源 GTA 6 (GTA VI) PC 模组加载器、ASI 运行时与 Rust SDK

[English](README.md) | **中文** | [Русский](README.ru.md) | [Español](README.es.md) | [Português](README.pt-BR.md) | [Türkçe](README.tr.md)

**[下载框架 (`viper-framework.zip`)](https://github.com/viper-community/viper/releases/latest)** &nbsp;&middot;&nbsp;
**[VIper 模组管理器（216+ 模组）](https://github.com/viper-community/viper-mod-manager)** &nbsp;&middot;&nbsp;
**[浏览 216+ GTA 6 模组](https://viper-mods.com/mods)** &nbsp;&middot;&nbsp;
**[安装指南](https://viper-mods.com/gta-6-mods-install-guide)** &nbsp;&middot;&nbsp;
**[Discord](https://discord.gg/4hbkVNgXy)**

</div>

---

**VIper Framework** 是一款适用于 PC 端离线单人 **GTA VI (GTA 6)**（Xbox Series `1.0.2.1` / `game_scarlett_master.exe`）的开源模组加载器、内存运行时（`viper_asi.dll`、`xinput1_4.dll`、`version.dll`、`viper_core.dll`）、内置 `F4` 修改器（Trainer）以及 `#![no_std]` Rust 模组开发 SDK。完全不修改原版游戏文件，支持 Windows 与 Linux/SteamOS（Wine/Proton）。

- **玩家一键安装 216+ 模组与游戏内浮层（`F10` / `Ctrl+R`）：** 请前往 **[VIper Mod Manager 模组管理器](https://github.com/viper-community/viper-mod-manager)** 或 **[viper-mods.com/download](https://viper-mods.com/download)**。
- **模组开发者或极简无界面加载器用户：** 本仓库即为您所需！

## 支持的运行环境 / 模拟器

开箱即用支持 **Darner、LARP / LARP-AMD / LarpCity、Clancy、ReVIctory、FoxHound、VIctory / VIctory-NVIDIA / VIctory-xmem、VODKA / VODKA Launcher、Ocean Drive、Aura、Vesper、DILIH** 以及 **Linux / SteamOS (Wine / Proton / PengVIn / xmem)**，并内置 **VISE 共存支持**（当 `xinput1_4.dll` 已被占用时自动回退至 `version.dll`）。

## 快速安装

1. 从 **[Releases](https://github.com/viper-community/viper/releases/latest)** 下载 **`viper-framework.zip`** 并解压。
2. 双击 **`install.bat`**（无需管理员权限），脚本会自动下载并校验（SHA-256）核心 DLL 并安装至所有检测到的运行环境 `mods\` 目录，不修改原版游戏文件。
3. 正常启动 GTA VI，游戏内按 **`F4`** 或 **`M`**（手柄 **`View + 十字键下`**）打开内置 VIper 修改器。
4. 将任意 VIper 模组 `.dll` 放入 `%LOCALAPPDATA%\VIper\mods\` 即可加载。

## 使用 Rust 开发 GTA 6 模组

使用官方模板 **[`viper-mods/mod-template`](https://github.com/viper-mods/mod-template)** 即可在 Windows、macOS 或 Linux 上交叉编译（无需 MSVC 或 Windows SDK），支持 1 秒实时热重载（Hot Reload）并可直接发布至 **[viper-mods.com/upload](https://viper-mods.com/upload)**。

完整英文文档：[**Writing a Mod**](docs/writing-a-mod.md) · [**Hot Reload**](docs/hot-reload.md) · [**Architecture**](docs/architecture.md) · [**AI Agent Skill**](.agents/skills/viper-modding/SKILL.md)

---

仅限离线单人模式使用，不包含任何游戏本体文件。基于 **[GPL-3.0-or-later](LICENSE)** 开源。
