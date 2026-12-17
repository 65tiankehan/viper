<div align="center">

<img src="media/portwatch/banner.jpg" alt="VIper Framework — загрузчик модов, ASI-рантайм, трейнер и Rust SDK для GTA VI (GTA 6) на ПК" width="100%" />

# VIper Framework: загрузчик модов, ASI-рантайм, трейнер и Rust SDK для GTA VI (GTA 6)

[English](README.md) | [中文](README.zh-CN.md) | **Русский** | [Español](README.es.md) | [Português](README.pt-BR.md) | [Türkçe](README.tr.md)

**[Скачать (`viper-framework.zip`)](https://github.com/viper-community/viper/releases/latest)** &nbsp;&middot;&nbsp;
**[VIper Mod Manager (216+ модов)](https://github.com/viper-community/viper-mod-manager)** &nbsp;&middot;&nbsp;
**[Каталог 216+ модов GTA 6](https://viper-mods.com/mods)** &nbsp;&middot;&nbsp;
**[Гайд по установке](https://viper-mods.com/gta-6-mods-install-guide)** &nbsp;&middot;&nbsp;
**[Discord](https://discord.gg/4hbkVNgXy)**

</div>

---

**VIper Framework** — открытый загрузчик модов, ASI/proxy-рантайм (`viper_asi.dll`, `xinput1_4.dll`, `version.dll`, `viper_core.dll`), встроенный `F4`-трейнер и `#![no_std]` Rust SDK для офлайн-режима **GTA VI (GTA 6)** (сборка Xbox Series `1.0.2.1` / `game_scarlett_master.exe`) на Windows и Linux/SteamOS (Wine/Proton). Оригинальные файлы игры остаются **полностью нетронутыми**.

- **Вы игрок и хотите устанавливать 216+ модов в 1 клик с внутриигровым оверлеем (`F10` / `Ctrl+R`)?** Перейдите в **[VIper Mod Manager](https://github.com/viper-community/viper-mod-manager)** или скачайте с **[viper-mods.com/download](https://viper-mods.com/download)**.
- **Вы разработчик модов или нужен минимальный загрузчик без GUI?** Этот репозиторий — для вас.

## Поддерживаемые раннеры и эмуляторы

Работает из коробки на **Darner, LARP / LARP-AMD / LarpCity, Clancy, ReVIctory, FoxHound, VIctory / VIctory-NVIDIA / VIctory-xmem, VODKA / VODKA Launcher, Ocean Drive, Aura, Vesper, DILIH** и **Linux / SteamOS (Wine / Proton / PengVIn / xmem)**, а также поддерживает совместную работу с **VISE** (автоматический fallback на `version.dll`, если `xinput1_4.dll` уже занят).

## Установка за 30 секунд

1. Скачайте **`viper-framework.zip`** со страницы **[Releases](https://github.com/viper-community/viper/releases/latest)** и распакуйте архив.
2. Запустите **`install.bat`** *(права администратора не требуются)* — скрипт загрузит и проверит по SHA-256 все DLL и установит `viper_asi.dll` во все найденные раннеры.
3. Запустите GTA VI как обычно и нажмите **`F4`** или **`M`** (на геймпаде: **`View + Вниз на крестовине`**), чтобы открыть встроенный трейнер VIper.
4. Для установки дополнительных модов поместите их `.dll` в `%LOCALAPPDATA%\VIper\mods\`.

## Разработка модов на Rust

Используйте официальный шаблон **[`viper-mods/mod-template`](https://github.com/viper-mods/mod-template)**: моды кросс-компилируются на Windows, macOS и Linux без MSVC и Windows SDK, поддерживают горячую перезагрузку за 1 секунду и публикуются напрямую на **[viper-mods.com/upload](https://viper-mods.com/upload)**.

Документация: [**Writing a Mod**](docs/writing-a-mod.md) · [**Hot Reload**](docs/hot-reload.md) · [**Architecture**](docs/architecture.md) · [**AI Agent Skill**](.agents/skills/viper-modding/SKILL.md)

---

Только для офлайн-игры. Не содержит файлов игры. Лицензия **[GPL-3.0-or-later](LICENSE)**.
