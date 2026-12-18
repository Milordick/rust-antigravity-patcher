# Agyptch

<p align="center">
  <strong>Автономная, сверхбыстрая утилита для снятия региональных блокировок в экосистеме Google Antigravity.</strong>
</p>

<p align="center">
  <a href="https://github.com/Milordick/rust-antigravity-patcher/releases/latest"><img src="https://img.shields.io/badge/LATEST%20RELEASE-V1.5.0-7950f2?style=for-the-badge&logo=github&logoColor=white" alt="Latest Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/LICENSE-GPL%20V3-007ec6?style=for-the-badge" alt="License"></a>
  <img src="https://img.shields.io/badge/PLATFORM-LINUX%20%7C%20ANDROID%20%7C%20MACOS%20%7C%20WIN-4caf50?style=for-the-badge" alt="Platform">
</p>
<p align="center">
  <img src="https://img.shields.io/badge/ARCHITECTURE-X86__64%20%7C%20ARM64-f0652f?style=for-the-badge" alt="Architecture">
  <a href="https://pay.cloudtips.ru/p/0ef570e5" target="_blank"><img src="https://img.shields.io/badge/SUPPORT-DONATE-ff5252?style=for-the-badge" alt="Donate"></a>
</p>

**Agyptch** — нативная утилита на Rust для снятия региональных ограничений и обхода проверки аккаунта в **Google Antigravity** (РФ, РБ и любые другие заблокированные регионы).

Позволяет полноценно запускать и использовать редактор кода **Antigravity IDE**, сервер языковых моделей **Antigravity 2.0 (Language Server)**, консольный интерфейс **agy CLI** и официальное расширение для **VS Code** без ошибок доступа. Работает на Linux, Android/Termux, macOS и Windows (x86_64 и ARM64).

Описание последнего релиза и список изменений — в отдельном файле [RELEASE.md](RELEASE.md).

---

## Возможности

- **Antigravity IDE**: обратимый патч `main.js` со снятием проверки `isGoogleInternal`, сохранением оригинала в комментарии `/*ag-unblock:...*/`, проверкой синтаксиса через `node --check`, очисткой V8-кэша и ad-hoc переподписью `.app` на macOS.
- **Antigravity 2.0 (Language Server)**: замена всех вхождений 10-байтового литерала `ineligible` → `inexigible` в `language_server` — без привязки к архитектуре; чтение версии приложения из `package.json` внутри `app.asar`.
- **Antigravity CLI (`agy` / `antigravity`)**: тот же литеральный гейт `ineligible` → `inexigible`, включая **Termux/Android ARM64**; опциональная блокировка URL автообновления (`--lock-update` / `--unlock-update`).
- **VS Code Extension**: guard от повторного скачивания бинаря и отключение проверки смены release-канала в `extension.js`; поддержка и старого неминифицированного, и современного минифицированного бандла (1.13.0+); патч бинарника `~/.gemini/bin/antigravity`.
- **Полная обратимость**: бэкапы `.agybak` / `.vscodebak` создаются из чистого билда и обновляются при апдейте; откат из бэкапа или на месте без бэкапа.
- **Безопасность**: проверка границ и исходных байт до первой записи, запрет симлинков, атомарная замена на POSIX с `fsync` и сохранением владельца/прав, reflink (`FICLONE`) при поддержке ФС.
- **Сверхбыстрый автопоиск**: гибридный параллельный поиск всех целей, переиспользование пути IDE для Manager, фильтрация имён до `stat`, дедупликация кандидатов, расширенные платформенные пути.
- **Кэширование**: статусы и SHA-256 кэшируются по ключу `path + size + mtime` в `scan_cache.json` — повторные запуски и TUI-обновления не перечитывают 250–350 МБ бинарники.
- **TUI в стиле Google Material Design 3** с поддержкой мыши, адаптацией под узкие экраны Termux и классическим нумерованным CLI.

---

## Поддерживаемые цели

| Компонент | Цель | Что меняется | Бэкап / откат |
|---|---|---|---|
| Antigravity IDE | `main.js` | `resetIsTierGCPTos(),true/*ag-unblock:this.<x>.isGoogleInternal*/)` + `node --check` + очистка кэша | `.agybak` или in-place revert |
| Antigravity 2.0 | `language_server` | все `ineligible` → `inexigible` | `.agybak` или in-place revert |
| Antigravity CLI | `agy` / `antigravity` | все `ineligible` → `inexigible` + опциональный update lock | `.agybak` или in-place revert |
| VS Code Extension | `extension.js` | skip-download guard + отключение смены канала | `.vscodebak` |
| VS Code binary | `~/.gemini/bin/antigravity` | все `ineligible` → `inexigible` | `.agybak` или in-place revert |

---

## Установка

Универсальные скрипты установки настраивают окружение, прописывают `agyptch` в `PATH` и создают совместимый алиас `open-ag-patcher`.

### Linux / macOS / Android (Termux)

```bash
curl -fsSL https://raw.githubusercontent.com/Milordick/rust-antigravity-patcher/main/install.sh | bash
```

Или локально из папки с проектом:

```bash
./install.sh
```

В Termux установщик сам определяет окружение, кладёт бинарник в `$PREFIX/bin`, применяет `termux-elf-cleaner` (если установлен) и при необходимости собирает утилиту из исходников.

### Windows (PowerShell)

```powershell
irm https://raw.githubusercontent.com/Milordick/rust-antigravity-patcher/main/install.ps1 | iex
```

Или локально:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

*(Либо двойным кликом по `install.bat`.)*

Готовые бинарники для всех платформ также публикуются в [релизах GitHub](https://github.com/Milordick/rust-antigravity-patcher/releases). После установки утилита доступна глобально:

```bash
agyptch
```

---

## Использование

### Режимы запуска

```bash
# Интерактивный TUI (по умолчанию в терминале)
agyptch

# Классическое нумерованное меню
agyptch --cli

# Проверка статусов всех компонентов
agyptch --check

# Пропатчить / откатить всё найденное
agyptch --patch-all
agyptch --restore-all

# Блокировка / разблокировка автообновления CLI
agyptch --lock-update
agyptch --unlock-update

# Самообновление и справка
agyptch --update
agyptch --version
agyptch --help
```

### Патч конкретного файла или каталога

```bash
agyptch /путь/к/main.js
agyptch /путь/к/extension.js
agyptch /путь/к/language_server
agyptch /путь/к/agy
agyptch "/Applications/Antigravity IDE.app"
```

Тип цели определяется по имени файла или структуре каталога.

### Интерфейс TUI

- `[ 1. Компоненты ]` — список целей, карточка выбранного файла, статус, версия, размер, SHA-256, кнопки патча/отката.
- `[ 2. Настройка путей ]` — 5 слотов путей: автопоиск или ручной ввод файла/каталога.
- `[ 3. Журнал событий ]` — история проверок, патчей, откатов и контрольных сумм.
- `[ 4. Обновления ]` — проверка и установка обновлений с GitHub.
- `[ 5. О программе ]` — авторы, ссылки на проект и первоисточник.

### Горячие клавиши

| Клавиша | Назначение |
|---|---|
| `1` .. `5` | Переход на соответствующую вкладку |
| `Tab` / `Shift+Tab` | Переключение фокуса: список ⇄ кнопки |
| `Enter` / `P` | Патч выбранного компонента / активация кнопки |
| `R` | Откат выбранного компонента |
| `A` | Пакетный патч всех найденных компонентов |
| `S` | Настройка путей (на вкладке «О программе» — SourceForge) |
| `L` | Журнал событий |
| `U` | Проверка обновлений |
| `O` | Открыть релизы / репозиторий проекта |
| `G` | Открыть страницу первоисточника на GitLab |
| `Q` / `Esc` | Выход |
| Мышь | Клик по вкладкам, компонентам, кнопкам |

---

## Архитектура и производительность

Утилита переписана с Python на Rust и использует низкоуровневые механизмы:

1. **Литеральный гейт `ineligible` → `inexigible`** — оба литерала ровно по 10 байт, размер и смещения файла неизменны; замена всех вхождений не зависит от архитектуры и ОС.
2. **SIMD-поиск (`memchr::memmem::Finder`)** — AVX2 на x86_64 и NEON на ARM64; проверка статуса делает ранний выход по первому вхождению.
3. **Валидация и атомарная замена** — проверка смещений, границ, размера и исходных байт до записи; временный файл в той же директории, `fsync`, сохранение владельца/прав, `FICLONE` для reflink на поддерживающих ФС.
4. **Pristine-бэкапы** — `.agybak` / `.vscodebak` создаются только из чистого файла и обновляются при обновлении приложения.
5. **SHA-256 и кэш статусов** — контрольные суммы «до/после» с журналированием; хеши и статусы кэшируются по `path + size + mtime`.
6. **Быстрый автопоиск** — IDE определяется один раз, Manager переиспользует путь IDE и выполняется параллельно с дешёвыми проверками CLI/VS Code; имена каталогов фильтруются до `stat`, кандидаты дедуплицируются до системных вызовов.
7. **Расширенные пути** — Linux/macOS, Termux/`$PREFIX`, `XDG_DATA_HOME`, Windows `%LOCALAPPDATA%`/`%ProgramFiles%`/`%ProgramData%`/Scoop/Chocolatey/npm, Flatpak VS Code, macOS `.app`.

Ориентировочные показатели на ARM64-устройстве:

| Характеристика | Значение |
|---|---|
| Холодный запуск (`--version`) | ~4–5 мс |
| Тёплый `--check` (кэш) | ~10–20 мс |
| Холодный `--check` (первый SHA-256) | ~300–350 мс, далее кэш |
| Потребление памяти | mmap / < 16 МБ |
| Размер релизного бинарника | ~2.2 МБ |

---

## Автопоиск путей

- **Antigravity IDE (`main.js`)**: `~/.local/opt/antigravity-ide`, `~/.local/share/antigravity-ide`, `~/Downloads/Antigravity IDE`, `~/Загрузки/Antigravity IDE`, `/opt/antigravity-ide`, `/opt/Antigravity IDE`, `/usr/lib/antigravity-ide`, `/usr/share/antigravity-ide`, `/Applications/*.app`, `$PREFIX/...`, `$XDG_DATA_HOME/...`, Windows-каталоги, затем portable-поиск в `Downloads`/`Desktop`/`Documents`/текущем каталоге/`$HOME` (глубина до 3, лимит 1500 каталогов).
- **Antigravity 2.0 (`language_server`)**: `resources/bin/language_server`, Antigravity IDE `resources/app/extensions/antigravity/bin/language_server*`, `~/.local/opt/antigravity`, `~/.local/share`, `/opt`, `/usr/share`, `/usr/lib`, `/usr/local/share`, `/usr/local/lib`, macOS `.app/Contents/Resources/bin`, Windows-каталоги, `$PREFIX`, `$XDG_DATA_HOME`, `PATH`.
- **Antigravity CLI (`agy` / `antigravity`)**: `PATH`, `$PREFIX/bin`, `/data/data/com.termux/files/usr/bin`, `~/.local/bin`, `~/bin`, `.gemini/antigravity-cli/bin`, `.gemini/bin`, `/usr/local/bin`, `/usr/bin`, `/opt/antigravity/bin`, `~/.local/opt`, Windows npm/Scoop/Chocolatey с glob-поиском версионных каталогов.
- **VS Code Extension (`extension.js`)**: `VSCODE_EXTENSIONS`, `~/.vscode/extensions`, Insiders, OSS, `~/.vscode-server`, VSCodium/Cursor/Windsurf, Flatpak VS Code, Windows-каталоги.
- **Бинарник VS Code (`~/.gemini/bin/antigravity`)**: `~/.gemini/bin` (`antigravity`/`agy`), `.gemini/antigravity-cli/bin`, Windows-каталоги и `PATH`.
- Ручные пути задаются в TUI (вкладка `2`) или в CLI (пункт `11`); принимаются как файлы, так и каталоги установки.

---

## Сборка из исходников

Требуется Rust 1.75+.

```bash
git clone https://github.com/Milordick/rust-antigravity-patcher.git
cd rust-antigravity-patcher/rust

# Тесты
cargo test

# Релизный бинарник
cargo build --release
# target/release/agyptch
```

### Сборка в Termux (Android ARM64)

```bash
pkg update
pkg install rust clang binutils
git clone https://github.com/Milordick/rust-antigravity-patcher.git
cd rust-antigravity-patcher/rust
cargo build --release
```

В `.cargo/config.toml` включено выравнивание страниц 16 КБ для `aarch64-linux-android` и musl-фолбэка (Android 15+). Готовый ассет `agyptch-android-arm64` также публикуется в релизах.

---

## Тестирование и совместимость

В репозитории 53 автотеста: unit-тесты ядра, parity-тесты гейтов, Termux/Android-тесты и тесты TUI.

```bash
cd rust
cargo test
```

Патчи проверены на реальных сборках и совпадают с эталонным Python-патчером байт-в-байт:

- Antigravity CLI 1.6.0 (linux-arm64) — 30 вхождений `ineligible` → `inexigible`;
- Antigravity IDE 2.10.0 (`main.js`);
- VS Code Extension 1.14.0 (`extension.js`);
- Antigravity Manager `language_server` 2.41.1.

Откат всех компонентов возвращает исходные файлы байт-в-байт.

---

## Структура репозитория

```text
.
├── rust/
│   ├── src/
│   │   ├── core/        # atomics, backups, cache, hash, literal gate, macOS helpers
│   │   ├── targets/     # agy, manager, ide, vscode, discovery
│   │   ├── ui/          # TUI (ratatui), CLI, тема и виджеты
│   │   ├── main.rs      # CLI-флаги и точка входа
│   │   └── update.rs    # самообновление
│   ├── tests/           # parity, termux, tui
│   ├── Cargo.toml
│   └── .cargo/config.toml
├── .cargo/config.toml   # флаги сборки (musl/Android/Windows)
├── install.sh           # установщик Linux/macOS/Termux
├── install.ps1          # установщик Windows
├── install.bat
├── README.md            # общий README проекта
├── RELEASE.md           # описание последнего релиза
└── LICENSE
```

---

## Атрибуция и первоисточник

- **Автор Rust-версии и оптимизаций**: **Coshick** ([Milordick/rust-antigravity-patcher](https://github.com/Milordick/rust-antigravity-patcher))
- **Автор оригинального проекта (Open AG Patcher, Python)**: **AvenCores**
  - GitLab оригинала: [https://gitlab.com/avencores/open-antigravity-patcher](https://gitlab.com/avencores/open-antigravity-patcher)
  - SourceForge оригинала: [https://sourceforge.net/projects/open-antigravity-patcher/](https://sourceforge.net/projects/open-antigravity-patcher/)
  - GitHub: [https://github.com/AvenCores/open-antigravity-patcher](https://github.com/AvenCores/open-antigravity-patcher)
- Метод литерального патча `ineligible` → `inexigible` перенесён из [ag-unblock-rs](https://github.com/kilobyt1/ag-unblock-rs).
- Базовые исследования смещений гейтов опираются на наработки [QNIX-Dev/eligibility-antigravity-patcher](https://github.com/QNIX-Dev/eligibility-antigravity-patcher).

---

## Поддержка автора

Если проект оказался для вас полезным, вы можете поддержать автора:

[![Donate](https://img.shields.io/badge/SUPPORT-DONATE-ff5252?style=for-the-badge)](https://pay.cloudtips.ru/p/0ef570e5)

Прямая ссылка на CloudTips: [pay.cloudtips.ru/p/0ef570e5](https://pay.cloudtips.ru/p/0ef570e5)

---

## Лицензия

Проект распространяется под лицензией **GNU General Public License v3.0 (GPL-3.0)** в соответствии с лицензией первоисточника.

Вы имеете право свободно использовать, изучать, модифицировать и распространять данное программное обеспечение при условии сохранения открытости исходного кода производных работ под лицензией GPL-3.0.

Полный текст лицензии — в файле [LICENSE](LICENSE).
