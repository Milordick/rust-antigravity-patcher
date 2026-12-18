## Agyptch v1.5.0

Сверхбыстрый нативный инструмент для снятия региональных ограничений (Geoblocking Bypass) в экосистеме Google Antigravity.

Полностью переписан с Python на Rust с интерактивным Google Material Design 3 интерфейсом (TUI) и поддержкой мыши.

---

### Загрузки и поддерживаемые платформы

| Архитектура | Файл | Платформа |
| :--- | :--- | :--- |
| Android ARM64 | [agyptch-android-arm64](https://github.com/Milordick/rust-antigravity-patcher/releases/download/v1.5.0/agyptch-android-arm64) | Android / Termux (Native Bionic ELF) |
| Linux x86_64 | [agyptch-linux-x86_64](https://github.com/Milordick/rust-antigravity-patcher/releases/download/v1.5.0/agyptch-linux-x86_64) | Ubuntu, Debian, Fedora, Arch (Static musl) |
| Linux ARM64 | [agyptch-linux-arm64](https://github.com/Milordick/rust-antigravity-patcher/releases/download/v1.5.0/agyptch-linux-arm64) | Raspberry Pi 4/5, Asahi Linux, ARM64 servers |
| macOS Apple Silicon | [agyptch-macos-arm64](https://github.com/Milordick/rust-antigravity-patcher/releases/download/v1.5.0/agyptch-macos-arm64) | M1, M2, M3, M4 Mac |
| macOS Intel | [agyptch-macos-x86_64](https://github.com/Milordick/rust-antigravity-patcher/releases/download/v1.5.0/agyptch-macos-x86_64) | macOS x86_64 (Intel) |
| Windows x64 | [agyptch-windows-x86_64.exe](https://github.com/Milordick/rust-antigravity-patcher/releases/download/v1.5.0/agyptch-windows-x86_64.exe) | Windows 10/11 x64 |
| Windows ARM64 | [agyptch-windows-arm64.exe](https://github.com/Milordick/rust-antigravity-patcher/releases/download/v1.5.0/agyptch-windows-arm64.exe) | Microsoft Surface Pro, Snapdragon X Elite/Plus |

---

### Быстрая установка в 1 команду

#### Linux / macOS / Android (Termux)
```bash
curl -fsSL https://raw.githubusercontent.com/Milordick/rust-antigravity-patcher/main/install.sh | bash
```

#### Windows (PowerShell)
```powershell
irm https://raw.githubusercontent.com/Milordick/rust-antigravity-patcher/main/install.ps1 | iex
```

---

### Что нового в v1.5.0:

- **Литеральный гейт `ineligible` → `inexigible` для CLI и Language Server**:
  - Antigravity CLI (`agy` / `antigravity`) и Antigravity 2.0 (`language_server`) теперь патчатся заменой всех вхождений 10-байтового protobuf-литерала `ineligible` на `inexigible` — без архитектурных machine-code сигнатур.
  - Размер файла и смещения не меняются; метод работает на x86_64 и ARM64 в Linux, macOS, Windows и **Termux/Android ARM64**.
  - Отказ на неподдерживаемой сборке, бэкап `.agybak` только из чистого билда с обновлением при апдейте, откат из бэкапа или побайтово на месте без бэкапа.
  - Сохранена блокировка URL автообновления: `--lock-update` / `--unlock-update`.

- **Обратимый патч Antigravity IDE (ag-unblock)**:
  - Замена `resetIsTierGCPTos(),this.<x>.isGoogleInternal` на `true` с сохранением оригинала в комментарии `/*ag-unblock:...*/` — откат возможен на месте без бэкапа.
  - Проверка синтаксиса `node --check` до записи (с защитой от подмены `node` из текущего каталога).
  - Очистка `CachedData` / `Code Cache/js` после патча и отката, ad-hoc переподпись `.app` на macOS.

- **Поддержка нового VS Code Extension (1.13.0+ / 1.14.0)**:
  - Поддержка минифицированного `extension.js`: имена `log`/`path`/`fs`/флага канала вычитываются из файла динамически.
  - Guard возвращает `{installPath, fellBackToExisting}`, проверка смены release-канала принудительно отключается (`!1` / `false`).
  - Дополнительно патчится бинарник `~/.gemini/bin/antigravity`; откат восстанавливает и `extension.js`, и бинарник.

- **Сверхбыстрый автопоиск и оптимизации**:
  - Все пять целей обнаруживаются быстро: IDE ищется один раз, Manager переиспользует путь IDE и выполняется параллельно с проверками CLI/VS Code.
  - Фильтрация имён каталогов до `stat`, дедупликация кандидатов до системных вызовов, проверка только релевантных подпутей для `.app`/обычных установок.
  - Расширено покрытие путей: Termux/`$PREFIX`, `XDG_DATA_HOME`, Flatpak VS Code, Windows `%LOCALAPPDATA%`/`%ProgramFiles%`/`%ProgramData%`/Scoop/Chocolatey/npm, macOS `.app`.
  - Кэш SHA-256 и статусов по ключу `path + size + mtime`: повторные `--check` и обновления TUI не перечитывают 250–350 МБ бинарники.
  - Ранний выход при проверке литералов, `memchr` SIMD-поиск, атомарная запись на POSIX с `fsync` и сохранением владельца/прав, reflink (`FICLONE`) на поддерживающих ФС.

- **Улучшения интерфейса и CLI**:
  - Брендинг **Agyptch** в CLI, TUI, `--version`/`--help` и установщиках.
  - Рабочий пункт `11` в классическом CLI для выбора своего пути (файл или каталог).
  - TUI-вкладка путей разрешает файлы и каталоги установки; `--patch-all` патчит в том числе VS Code-бинарник.
  - Аргумент-путь `agyptch /путь/к/файлу` автоматически определяет тип цели (main.js, extension.js, language_server, agy).

- **Termux / Android ARM64**:
  - Выравнивание страниц 16 КБ для `aarch64-linux-android` и musl-фолбэка в `.cargo/config.toml` (Android 15+).
  - `install.sh` автоматически определяет Termux, использует `$PREFIX/bin`, применяет `termux-elf-cleaner` и при необходимости собирает бинарник из исходников.

- **Точность и тесты**:
  - 53 автотеста (unit, parity, Termux/Android, TUI).
  - Проверено на реальных сборках: патч **байт-в-байт** совпадает с эталонным Python-патчером для AGY CLI 1.6.0, IDE 2.10.0, VS Code Extension 1.14.0 и Manager `language_server` 2.41.1; откат возвращает оригинал байт-в-байт.

---

### Поддержка автора

Если проект оказался для вас полезным, вы можете поддержать автора:

[![Donate](https://img.shields.io/badge/SUPPORT-DONATE-ff5252?style=for-the-badge)](https://pay.cloudtips.ru/p/0ef570e5)

Прямая ссылка на CloudTips: [pay.cloudtips.ru/p/0ef570e5](https://pay.cloudtips.ru/p/0ef570e5)

---

**Автор:** Coshick ([Milordick/rust-antigravity-patcher](https://github.com/Milordick/rust-antigravity-patcher))  
**Оригинальная идея:** AvenCores  
**Лицензия:** GNU General Public License v3.0 (GPL-3.0)
