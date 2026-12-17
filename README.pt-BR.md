<div align="center">

<img src="media/portwatch/banner.jpg" alt="VIper Framework — carregador de mods, runtime ASI, trainer e SDK em Rust para GTA VI (GTA 6) no PC" width="100%" />

# VIper Framework: Carregador de Mods, Runtime ASI e SDK Rust para GTA VI (GTA 6)

[English](README.md) | [中文](README.zh-CN.md) | [Русский](README.ru.md) | [Español](README.es.md) | **Português** | [Türkçe](README.tr.md)

**[Baixar (`viper-framework.zip`)](https://github.com/viper-community/viper/releases/latest)** &nbsp;&middot;&nbsp;
**[VIper Mod Manager (216+ Mods)](https://github.com/viper-community/viper-mod-manager)** &nbsp;&middot;&nbsp;
**[Mods de GTA 6 em Português](https://viper-mods.com/pt-br/gta-6-mods)** &nbsp;&middot;&nbsp;
**[Guia de Instalação](https://viper-mods.com/pt-br/gta-6-mods-install-guide)** &nbsp;&middot;&nbsp;
**[Discord](https://discord.gg/4hbkVNgXy)**

</div>

---

**VIper Framework** é o carregador de mods open-source, runtime ASI/proxy (`viper_asi.dll`, `xinput1_4.dll`, `version.dll`, `viper_core.dll`), trainer `F4` integrado e SDK `#![no_std]` em Rust para **GTA VI (GTA 6)** modo história offline (build Xbox Series `1.0.2.1`) no Windows PC e Linux/SteamOS (Wine/Proton), mantendo seus arquivos originais **100% intactos**.

- **Você é jogador e quer instalar 216+ mods em 1 clique com overlay no jogo (`F10` / `Ctrl+R`)?** Use o **[VIper Mod Manager](https://github.com/viper-community/viper-mod-manager)** ou baixe em **[viper-mods.com/download](https://viper-mods.com/download)**.
- **Você é desenvolvedor de mods ou quer um carregador minimalista sem interface?** Este repositório é para você.

## Runtimes Suportados

Compatível com **Darner, LARP / LARP-AMD / LarpCity, Clancy, ReVIctory, FoxHound, VIctory / VIctory-NVIDIA / VIctory-xmem, VODKA / VODKA Launcher, Ocean Drive, Aura, Vesper, DILIH** e **Linux / SteamOS (Wine / Proton / PengVIn / xmem)**, com coexistência automática com o **VISE** via `version.dll`.

## Instalação Rápida

1. Baixe **`viper-framework.zip`** em **[Releases](https://github.com/viper-community/viper/releases/latest)** e extraia o arquivo.
2. Clique duas vezes em **`install.bat`** *(sem precisar de administrador)* — ele baixa, valida via SHA-256 e instala o carregador nos emuladores detectados.
3. Abra o GTA VI normalmente e aperte **`F4`** ou **`M`** (controle: **`View + D-pad baixo`**) para abrir o VIper Trainer.

## Criar Mods em Rust

Comece pelo template oficial **[`viper-mods/mod-template`](https://github.com/viper-mods/mod-template)** (compila no Windows, macOS e Linux sem MSVC), teste ao vivo com Hot Reload e publique em **[viper-mods.com/upload](https://viper-mods.com/upload)**.

Guias em português: **[Mods de GTA 6](https://viper-mods.com/pt-br/gta-6-mods)** · **[Trainer GTA 6](https://viper-mods.com/pt-br/gta-6-trainer)** · **[Mod Menu GTA 6](https://viper-mods.com/pt-br/gta-6-mod-menu)** · **[Guia de Instalação](https://viper-mods.com/pt-br/gta-6-mods-install-guide)**

---

Apenas para modo offline single-player. Não contém arquivos do jogo. Licença **[GPL-3.0-or-later](LICENSE)**.
