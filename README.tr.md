<div align="center">

<img src="media/portwatch/banner.jpg" alt="VIper Framework — GTA VI (GTA 6) PC için açık kaynak mod yükleyici, ASI çalışma zamanı, trainer ve Rust SDK" width="100%" />

# VIper Framework: GTA VI (GTA 6) Mod Yükleyici, ASI Runtime & Rust SDK

[English](README.md) | [中文](README.zh-CN.md) | [Русский](README.ru.md) | [Español](README.es.md) | [Português](README.pt-BR.md) | **Türkçe**

**[İndir (`viper-framework.zip`)](https://github.com/viper-community/viper/releases/latest)** &nbsp;&middot;&nbsp;
**[VIper Mod Manager (216+ Mod)](https://github.com/viper-community/viper-mod-manager)** &nbsp;&middot;&nbsp;
**[216+ GTA 6 Moduna Göz At](https://viper-mods.com/mods)** &nbsp;&middot;&nbsp;
**[Kurulum Rehberi](https://viper-mods.com/gta-6-mods-install-guide)** &nbsp;&middot;&nbsp;
**[Discord](https://discord.gg/4hbkVNgXy)**

</div>

---

**VIper Framework**, Windows PC ve Linux/SteamOS (Wine/Proton) üzerinde çevrimdışı tek oyunculu **GTA VI (GTA 6)** (Xbox Series `1.0.2.1`) için açık kaynak mod yükleyici, ASI/proxy çalışma zamanı (`viper_asi.dll`, `xinput1_4.dll`, `version.dll`, `viper_core.dll`), dahili `F4` trainer ve `#![no_std]` Rust SDK'dır. Orijinal oyun dosyalarınıza **hiç dokunmaz**.

- **Oyuncuysanız ve tek tıkla 216+ mod + oyun içi arayüz (`F10` / `Ctrl+R`) istiyorsanız:** **[VIper Mod Manager](https://github.com/viper-community/viper-mod-manager)** veya **[viper-mods.com/download](https://viper-mods.com/download)** adresini kullanın.
- **Mod geliştiriciyseniz veya arayüzsüz hafif bir yükleyici arıyorsanız:** Doğru depodasınız!

## Desteklenen Çalıştırıcılar

**Darner, LARP / LARP-AMD / LarpCity, Clancy, ReVIctory, FoxHound, VIctory / VIctory-NVIDIA / VIctory-xmem, VODKA / VODKA Launcher, Ocean Drive, Aura, Vesper, DILIH** ve **Linux / SteamOS (Wine / Proton / PengVIn / xmem)** ile kutudan çıktığı gibi çalışır ve `version.dll` üzerinden **VISE** ile birlikte çalışmayı destekler.

## Hızlı Kurulum

1. **[Releases](https://github.com/viper-community/viper/releases/latest)** sayfasından **`viper-framework.zip`** dosyasını indirin ve klasöre çıkarın.
2. **`install.bat`** dosyasına çift tıklayın *(yönetici izni gerekmez)*. Gerekli DLL'leri SHA-256 doğrulamasıyla indirir ve algılanan tüm çalıştırıcılara kurar.
3. GTA VI'yı normal şekilde başlatın ve dahili VIper Trainer'ı açmak için **`F4`** veya **`M`** (kontrolcü: **`View + D-pad aşağı`**) tuşlarına basın.

## Rust ile Mod Geliştirme

Resmi şablon **[`viper-mods/mod-template`](https://github.com/viper-mods/mod-template)** ile MSVC gerektirmeden Windows, macOS ve Linux'ta mod derleyebilir, canlı Hot Reload ile test edebilir ve **[viper-mods.com/upload](https://viper-mods.com/upload)** üzerinden yayınlayabilirsiniz.

---

Yalnızca çevrimdışı tek oyunculu kullanım içindir. Oyun dosyası içermez. **[GPL-3.0-or-later](LICENSE)** lisansı altındadır.
