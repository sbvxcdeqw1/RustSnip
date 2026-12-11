<img src="shell/assets/rust-snip.png" width="92" alt="Значок RustSnip">

# RustSnip

Утилита для снимков экрана под Windows, написанная на Rust с нативным интерфейсом Win32.

- **Win+Shift+S** и **Print Screen** открывают выделение области. Можно захватить весь рабочий стол, включая несколько мониторов.
- Снимок сразу попадает в буфер обмена. Щелчок по превью справа внизу открывает редактор.
- В редакторе доступны перо, маркер, обрезка, отмена, копирование и сохранение в PNG.
- Установщик добавляет RustSnip в меню «Пуск» и запускает его при входе в Windows. Чтобы отключить горячие клавиши до следующего запуска, выберите «Выход» в меню значка рядом с часами.

Установщик для **Windows x64** находится в [Releases](../../releases).

## Сборка

Нужны Rust с целевой платформой `x86_64-pc-windows-msvc`, инструменты сборки MSVC и Windows SDK.

```powershell
cargo test --manifest-path shell/Cargo.toml --locked --release --bin RustSnip
cargo build --manifest-path shell/Cargo.toml --locked --release --bin RustSnip
```

Сборка установщика в Inno Setup 6.7.4:

```powershell
$exe = (Resolve-Path 'shell/target/release/RustSnip.exe').Path
$out = Join-Path (Get-Location) 'dist'
ISCC "/DSourceExe=$exe" "/O$out" installer/rust-snip.iss
```

Лицензия [AGPL-3.0-only](LICENSE).
