<div align="center">

<img src="media/portwatch/banner.jpg" alt="VIper Framework — cargador de mods, runtime ASI, trainer y SDK en Rust para GTA VI (GTA 6) en PC" width="100%" />

# VIper Framework: Cargador de Mods, Runtime ASI y SDK en Rust para GTA VI (GTA 6)

[English](README.md) | [中文](README.zh-CN.md) | [Русский](README.ru.md) | **Español** | [Português](README.pt-BR.md) | [Türkçe](README.tr.md)

**[Descargar (`viper-framework.zip`)](https://github.com/viper-community/viper/releases/latest)** &nbsp;&middot;&nbsp;
**[VIper Mod Manager (216+ Mods)](https://github.com/viper-community/viper-mod-manager)** &nbsp;&middot;&nbsp;
**[Mods de GTA 6 en Español](https://viper-mods.com/es/gta-6-mods)** &nbsp;&middot;&nbsp;
**[Guía de Instalación](https://viper-mods.com/es/gta-6-mods-install-guide)** &nbsp;&middot;&nbsp;
**[Discord](https://discord.gg/4hbkVNgXy)**

</div>

---

**VIper Framework** es el cargador de mods de código abierto, runtime ASI/proxy (`viper_asi.dll`, `xinput1_4.dll`, `version.dll`, `viper_core.dll`), trainer `F4` integrado y SDK `#![no_std]` en Rust para **GTA VI (GTA 6)** modo historia offline (compilación Xbox Series `1.0.2.1`) en PC con Windows y Linux/SteamOS (Wine/Proton), manteniendo los archivos originales del juego **100% intactos**.

- **¿Eres jugador y quieres instalar 216+ mods en 1 clic con overlay en el juego (`F10` / `Ctrl+R`)?** Usa **[VIper Mod Manager](https://github.com/viper-community/viper-mod-manager)** o descárgalo en **[viper-mods.com/download](https://viper-mods.com/download)**.
- **¿Eres desarrollador de mods o prefieres un cargador ligero sin interfaz?** Este es tu repositorio.

## Runtimes Compatibles

Compatible con **Darner, LARP / LARP-AMD / LarpCity, Clancy, ReVIctory, FoxHound, VIctory / VIctory-NVIDIA / VIctory-xmem, VODKA / VODKA Launcher, Ocean Drive, Aura, Vesper, DILIH** y **Linux / SteamOS (Wine / Proton / PengVIn / xmem)**, además de coexistencia automática con **VISE** mediante `version.dll`.

## Instalación Rápida

1. Descarga **`viper-framework.zip`** desde **[Releases](https://github.com/viper-community/viper/releases/latest)** y descomprímelo.
2. Haz doble clic en **`install.bat`** *(sin permisos de administrador)*. Descarga y verifica por SHA-256 los binarios e instala `viper_asi.dll` en todos los emuladores detectados.
3. Inicia GTA VI normalmente y pulsa **`F4`** o **`M`** (mando: **`View + Cruceta abajo`**) para abrir el VIper Trainer.

## Crear Mods en Rust

Comienza desde la plantilla oficial **[`viper-mods/mod-template`](https://github.com/viper-mods/mod-template)** (compila en Windows, macOS y Linux sin MSVC), prueba cambios en vivo con Hot Reload y publica tu mod en **[viper-mods.com/upload](https://viper-mods.com/upload)**.

Guías en español: **[Mods de GTA 6](https://viper-mods.com/es/gta-6-mods)** · **[Trainer GTA 6](https://viper-mods.com/es/gta-6-trainer)** · **[Mod Menu GTA 6](https://viper-mods.com/es/gta-6-mod-menu)** · **[Guía de Instalación](https://viper-mods.com/es/gta-6-mods-install-guide)**

---

Solo para modo un jugador offline. No incluye archivos del juego. Licencia **[GPL-3.0-or-later](LICENSE)**.
