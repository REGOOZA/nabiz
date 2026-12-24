# Nabız

**Windows için Rust ile yazılmış, hafif ve kapsamlı bir görev yöneticisi.**

Bir programı kapatmadan önce neyin açık kaldığını söyler, bilgisayarı donduracak uygulamayı fark edip sorar, son 60 günde neyi ne kadar kullandığını gösterir. Saatin yanında beklerken 3-4 MB RAM tutar.

*[English summary below](#english)*

![Performans sayfası](resimler/performans.png)

## İndir ve kur

**[Nabiz-Kur.exe dosyasını indir](https://github.com/REGOOZA/nabiz/releases/latest/download/Nabiz-Kur.exe)** (2,7 MB), aç ve **Kur**'a bas. Başka hiçbir şey yüklemen gerekmez, yönetici izni de istemez.

Program imzasız olduğu için Windows ilk açılışta "Windows kişisel bilgisayarınızı korudu" diyebilir. Kaldırmak için Ayarlar > Uygulamalar > Nabız.

## Neden yaptım?

Windows'un Görev Yöneticisi bir programı sorgusuz kapatır, kaydetmediğin iş de gider. Nabız önce bakar: kaydedilmemiş belge, açık dosya, çalışan alt program varsa söyler ve sorar.

## Neler yapıyor?

### Süreçler ve bellek
- **Sorarak kapatır.** Açık pencere, dosya, bağlantı ve alt süreçleri gösterir. Windows'un çalışması için gereken süreçleri korur.
- **RAM kontrolü.** Uygulamaya RAM sınırı koyma, arka planı boşaltma, sürekli şişen uygulamayı bildirme.
- **Donma koruması.** Bellek biterken hızla şişen uygulamayı duraklatır ve küçük bir pencereyle sorar. Cevap gelmezse kapatır.
- **Uyuyan uygulamalar.** Senin seçtiğin uygulamaları bakmadığın zaman dondurup RAM'ini boşaltır, dönünce uyandırır.
- **Uygulama başına internet.** Anlık hız ve toplam kullanım.
- **İnternet sınırı.** Ağ sayfası her uygulamanın bugün ve son 30 günde ne kadar internet kullandığını gösterir. "Steam günde en çok 5 GB" gibi günlük miktar ve yükleme hızı sınırı koyabilir, ya da internetini tek düğmeyle kesebilirsin. Dolunca o uygulamanın interneti gece yarısına kadar kesilir. İndirme hızı sınırlanamaz, Windows buna sürücüsüz izin vermiyor.

![Bellek sayfası](resimler/bellek.png)

![Donma koruması uyarısı](resimler/koruma.png)

### Geçmiş ve disk
- **60 günlük kayıt.** Bilgisayar hangi gün ne kadar açık kaldı, hangi uygulama ne kadar kullanıldı.
- **Disk temizliği.** Klasör boyutları, büyük dosyalar, kopyalar. Silinen her şey Geri Dönüşüm Kutusu'na gider.
- **Dosya kullanımda mı?** Windows "Dosya Kullanılıyor" hatası verince küçük bir pencere kendiliğinden açılır, dosyayı tutan programı söyler ve oradan kapatır. Sağ tık menüsünden de çağrılır.

### Günlük kolaylıklar
- **Hızlı arama:** uygulama, dosya ve "chrome kapat" gibi komutlar.
- **Pano geçmişi:** son kopyaladıkların, bilgisayarında şifreli durur.
- **Çalışma modları:** oyun ya da performans için gereksizleri sorarak kapatır, mod bitince geri açar.
- Başlangıç programları, hizmetler, ağ bağlantıları, CMD ve PowerShell kısayolları.
- Windows Türkçeyse Türkçe, değilse İngilizce açılır.

## Kısayollar

| Tuş | Ne yapar |
|---|---|
| `Ctrl+Alt+N` | Nabız'ı açar |
| `Alt+Boşluk` | Hızlı arama (doluysa `Alt+Shift+Boşluk`) |
| `Ctrl+Alt+V` | Pano geçmişi |
| `Delete` | Seçili süreci kapatır |

## Ne kadar RAM kullanıyor?

8 GB RAM'li bir Windows 11 bilgisayarda ölçülen özel bellek:

| Durum | Nabız | Windows Görev Yöneticisi |
|---|---|---|
| Saatin yanında beklerken | 3-4 MB | - |
| Pencere açık | 25-37 MB | 90-120 MB |
| Görev çubuğunda küçültülmüş | 25-30 MB | yaklaşık 104 MB |

Pencere kapanınca Nabız kendini küçük haliyle yeniden başlatır. Çizim kütüphaneleri pencere açılana kadar yüklenmez.

## Gizlilik

Nabız internete hiçbir şey göndermez. Ayarlar, kullanım geçmişi ve pano kayıtları yalnız programın kendi klasöründe durur. Pano geçmişi Windows hesabına bağlı olarak şifrelenir; şifreye, anahtara ya da kart numarasına benzeyenleri kaydetmemeye çalışır ama hepsini tanıyamaz. İstemezsen Ayarlar'dan kapatabilirsin.

## Derleme

Kendin derlemek istersen:

1. [Rust](https://rustup.rs) (MSVC) ve Visual Studio Build Tools'u (C++ ve Windows SDK) kur.
2. Projeyi indirip derle:

```powershell
git clone https://github.com/REGOOZA/nabiz.git
cd nabiz
cargo build --release
```

Program `target\release\nabiz.exe` olarak çıkar. Bu dosyanın adını `Nabiz-Kur.exe` yaparsan kurulum ekranıyla açılır. Testler için: `cargo test`

## Bilinen durumlar

- **Windows Defender uyarısı.** Program imzasız. Geliştirme sırasında Defender birkaç derlemeyi `Trojan:Win32/Bearfoos.A!ml` adıyla engelledi, tanımlar güncellenince aynı dosyaya izin verdi. Adındaki `!ml` bunun makine öğrenmesi tahmini olduğunu gösterir. Kaynak kodun tamamı burada, kendin inceleyip derleyebilirsin.
- Yalnız bir bilgisayarda (Windows 11, 64 bit) denendi.
- Hizmet durdurma gibi bazı işlemler yönetici izni ister.

## Teknik

Arayüz kütüphanesi ya da web tarayıcısı yok: pencere doğrudan Direct2D ile çiziliyor. Tek bağımlılık Microsoft'un [`windows`](https://github.com/microsoft/windows-rs) paketleri. Kod Claude Code yardımıyla yazıldı.

---

## English

**Pulse** (called **Nabız** on Turkish Windows) is a lightweight, full-featured task manager for Windows, written in Rust.

- **Asks before it kills:** warns about unsaved documents, open files and child processes.
- **Freeze protection:** pauses a runaway app before memory runs out, then asks you.
- **Memory tools:** per-app RAM limits, leak warnings, sleeping apps.
- **60-day history** of uptime and app usage, stored only on your PC.
- **Extras:** disk cleanup, a popup that names the program behind a "File In Use" error, per-app internet usage for today and the last 30 days, daily limits and an internet off switch per app, quick search, encrypted clipboard history, work modes, per-app network usage.
- Uses about 3-4 MB of RAM in the tray and 25-37 MB with the window open.
- The interface is Turkish on Turkish Windows and English everywhere else.

**[Download the installer](https://github.com/REGOOZA/nabiz/releases/latest/download/Nabiz-Kur.exe)** (2.7 MB), open it and click **Install**. Nothing else is needed and it does not ask for admin rights. To build it yourself, install Rust (MSVC) with the Visual Studio Build Tools, then run `cargo build --release`.

The program is unsigned. Windows Defender blocked some builds during development as `Trojan:Win32/Bearfoos.A!ml`, a machine-learning guess, and allowed the same file after a definition update. All of the source is here to inspect.
