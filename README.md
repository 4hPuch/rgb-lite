<p align="center">
  <img src="assets/icon-256.png" width="128" alt="RGB-Lite">
</p>

<h1 align="center">RGB-Lite</h1>

<p align="center">
  Controlador RGB nativo para Windows con editor del LCD CP3/DS360,<br>
  efectos por LED y temperaturas de CPU/GPU superpuestas.
</p>

<p align="center">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-1.92%2B-000000?logo=rust&logoColor=white">
  <img alt="Windows" src="https://img.shields.io/badge/Windows-10%20%2F%2011-0078D6?logo=windows&logoColor=white">
  <img alt="License" src="https://img.shields.io/badge/license-MIT-green.svg">
  <img alt="Version" src="https://img.shields.io/badge/version-0.15.15-blue.svg">
  <a href="https://github.com/4hPuch">
    <img alt="GitHub" src="https://img.shields.io/badge/GitHub-4hPuch-181717?logo=github&logoColor=white">
  </a>
  <a href="https://github.com/4hPuch/rgb-lite/actions/workflows/ci.yml">
    <img alt="CI" src="https://github.com/4hPuch/rgb-lite/actions/workflows/ci.yml/badge.svg">
  </a>
</p>

## Vista previa

<p align="center">
  <img src="assets/ui-preview.png" width="920" alt="Interfaz principal de RGB-Lite">
</p>

<p align="center">
  <sub>Interfaz principal: lienzo del PC, inspector de color/efectos y panel de dispositivos.</sub>
</p>

Para añadir una demo animada, guarda un GIF en `assets/demo.gif` y cambia la imagen anterior por:

```markdown
![Demo de RGB-Lite](assets/demo.gif)
```

## Qué es

RGB-Lite es una aplicación **portable para Windows** escrita en Rust. Habla directamente con el hardware mediante SMBus, HID, NVAPI y el protocolo serie de la CP3; **no necesita OpenRGB, su servidor ni su SDK**.

Está pensada para un equipo concreto y para el LCD de la **PCCOOLER CPS DS360 Display**, pero la arquitectura separa claramente los protocolos de hardware, el motor de efectos y la interfaz.

- Un único `.exe`; la configuración vive junto al ejecutable.
- GUI nativa con `egui`, sin Qt ni runtime web.
- Bandeja del sistema y modo `--tray` sin ventana.
- Sin telemetría, sin base de datos y sin servicios en segundo plano.
- Configuración atómica en `config.json` y perfiles portables en `profiles/`.

## Características

### Iluminación

- **RAM DDR5 RGB ENE** por SMBus (G.Skill Trident Z5, Geil y compatibles).
- **GPU ASUS con ENE** por el I2C de NVIDIA (`0x67`).
- **GPU MSI con ITE9** por NVAPI (`0x68`).
- **Placa MSI Mystic Light** por HID.
- **Placas ASUS Aura con ENE** por SMBus, condicionadas a SMBIOS ASUS.
- **Teclado SteelSeries Apex Pro TKL Gen 3** por HID.
- **Modos nativos ENE** (estático, respiración, arcoíris, ciclo, parpadeo) que siguen funcionando sin la app.
- **Modelo por LED**: zonas, segmentos, mapas de matriz y edición LED a LED.
- **Efectos por LED**: onda, degradado, cometa, persecución, arcoíris y respiración.
- **Audio reactivo**, ecualizador, ambilight y ambilight de bordes.
- **Capas por zona**: una segunda fuente mezclada con opacidad sobre el efecto base.

### Interfaz

- Lienzo vectorial del PC en corte frontal con **14 zonas interactivas**.
- 10 ventiladores animados a 60 FPS con interpolación de color.
- Inspector compacto: color, presets, modo, brillo, velocidad, `Sync All` y guardado automático.
- **Deshacer/rehacer** (`Ctrl+Z` / `Ctrl+Y`) y restauración del estado inicial.
- Editor **Avanzado** por zona y LED.
- **Perfiles** portables y **escenas** por aplicación, inactividad o atajo.
- Atajos `Ctrl+1…9` y `Ctrl+Alt+1…9`.
- **API JSON local** opcional y **puente OpenRGB** compatible con el SDK.
- Diagnóstico integrado con `--doctor` y `--probe`.
- Inicio automático por tarea programada elevada o clave `Run`.

### Pantalla AIO CP3/DS360

- Detección automática del LCD **240×320** por USB CDC (`1D6B:0112`).
- Imagen, vídeo MP4 y GIF animado.
- Formatos de imagen: PNG, JPEG, BMP, GIF, WebP, TIFF, ICO, HDR, EXR, TGA, DDS, QOI y PNM.
- Vídeos optimizados a 240×320/30 fps con Media Foundation.
- GIF animados convertidos a MP4.
- Vista previa animada, encuadre con arrastre y botón **Centrar**.
- Ajuste **Ajustar / Rellenar / Estirar**, rotación y brillo.
- **Temperaturas CPU/GPU** superpuestas, con posición, rotación, tamaño y disposición vertical/horizontal.
- Actualización automática de la imagen cada 1/2/5/10/30 s mientras el proceso está en la bandeja.
- Recuperación del puerto COM3 por software con **Reiniciar pantalla**.

## Hardware probado

| Componente | Modelo / protocolo | Estado |
| --- | --- | --- |
| Placa | MSI MAG B650 Tomahawk WiFi · Mystic Light HID | Probado |
| GPU | ASUS ROG STRIX RTX 4070 Ti · ENE por NVAPI I2C | Probado |
| RAM | 2× G.Skill Trident Z5 RGB · ENE SMBus | Probado |
| Teclado | SteelSeries Apex Pro TKL Gen 3 · HID | Probado |
| LCD | PCCOOLER CPS DS360 Display BK · CP3 | Probado |
| CPU temp | AMD Zen · PawnIO `AMDFamily17.bin` | Probado |

## Arquitectura

```text
src/
├── main.rs              CLI, logging, elevación, rutas GUI/headless
├── cli.rs               Argumentos con clap
├── elevate.rs           Relanzado con UAC
├── instance.rs          Instancia única
├── profiles.rs          Perfiles portables
├── automation.rs        Escenas por aplicación e inactividad
├── api.rs               API JSON local
├── diagnostics.rs       --doctor
├── sensors.rs           Temperaturas CPU/GPU
├── aio_display.rs       Protocolo CP3, imagen/vídeo/GIF y envío
├── aio_overlay.rs       Texto de temperaturas sobre el lienzo
├── controller.rs        Estado compartido y guardado
├── config/
│   ├── schema.rs        Configuración serde
│   └── startup.rs       Run key y tarea programada
├── hal/
│   ├── ene.rs           RAM DDR5 ENE y GPU ASUS ENE
│   ├── ite9.rs          GPU MSI ITE9
│   ├── msi_hid.rs       MSI Mystic Light
│   ├── steelseries_hid.rs
│   ├── nvapi.rs         I2C NVIDIA y temperatura GPU
│   ├── pawnio.rs        SMBus y temperatura CPU AMD
│   ├── dmi.rs           SMBIOS
│   ├── bus_manager.rs   Mutex por bus y rate limit
│   ├── device_guard.rs  Candado exclusivo
│   └── mock_device.rs   Hardware simulado
├── drivers/             Descubrimiento y frames por dispositivo
├── engine/
│   ├── mod.rs           Color efectivo
│   └── animator.rs      Reloj de 60 Hz y scheduler
└── ui/
    ├── pc_canvas.rs     Lienzo vectorial
    ├── tray.rs          Bandeja y modo headless
    └── window.rs        Inspector, escenas, AIO y ajustes
```

Flujo principal:

1. `controller::Core` detecta hardware y mantiene el estado.
2. `engine::Animator` calcula un frame de LEDs por dispositivo.
3. `hal::bus_manager` serializa y limita las escrituras por bus.
4. `ui` solo lee el estado y envía comandos; nunca bloquea esperando un bus.
5. La AIO se gestiona aparte: se prepara el medio, se compone la superposición y se envía por COM.

## Requisitos

- **Windows 10/11 x64**.
- **Rust 1.92+** con toolchain MSVC:
  ```powershell
  rustup default stable-x86_64-pc-windows-msvc
  ```
- **Visual Studio Build Tools** con *Desarrollo para el escritorio con C++* y Windows SDK.
- **PawnIO** instalado para RAM DDR5 y temperatura de CPU AMD:
  <https://pawnio.eu>
- Driver **NVIDIA** estándar para GPU e I2C NVAPI.
- Para el LCD, la CP3/DS360 conectada por USB.

### Permisos

- La GUI solicita **UAC** automáticamente para acceder a PawnIO/SMBus.
- Si cancelas el UAC, GPU, placa y teclado siguen funcionando; la RAM y la temperatura de CPU aparecen como no disponibles.
- `--apply` / `--tray` no piden UAC: para el inicio automático se usa una **tarea programada elevada**.

## Instalación y uso

### Desde el código

```powershell
git clone https://github.com/4hPuch/rgb-lite.git
cd rgb-lite
cargo build --release
.\target\release\rgb-lite.exe
```

### ZIP portable

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
# dist\rgb-lite-<versión>-portable.zip
```

Descomprime el ZIP en una carpeta escribible, preferiblemente fuera de `Program Files`. En el primer arranque se crea `config.json` junto al `.exe`.

### Primeras pruebas

```powershell
# UI con 7 componentes simulados, sin hardware
.\rgb-lite.exe --mock

# Diagnóstico del entorno
.\rgb-lite.exe --doctor

# Aplicar configuración y salir
.\rgb-lite.exe --apply --apply-exit

# Aplicar y quedar en la bandeja
.\rgb-lite.exe --apply --tray
```

### Variables de entorno opcionales

No hace falta un archivo `.env`; la app no lo carga automáticamente. Puedes definir:

```powershell
$env:RGB_LITE_CONFIG  = "C:\RGB-Lite-test\config.json"
$env:RGB_LITE_PROFILES = "C:\RGB-Lite-test\profiles"
$env:RGB_LITE_LOG     = "C:\RGB-Lite-test\rgb-lite.log"
$env:RUST_LOG         = "debug"
```

Hay una plantilla comentada en `.env.example`.

## Uso de la CLI

| Bandera | Efecto |
| --- | --- |
| `--mock` | Sustituye el hardware por 7 componentes simulados. |
| `--no-elevate` | No solicita UAC; la RAM no estará disponible. |
| `--doctor` | Diagnóstico de configuración, permisos, PawnIO, NVAPI, HID y conflictos. |
| `--probe` | Escribe y relee un color en cada zona (RAM/GPU). |
| `--list-devices` | Lista dispositivos, zonas y LEDs. |
| `--device <ID\|N>` | Selecciona un dispositivo. |
| `--zone <N>` | Selecciona una zona. |
| `--color <HEX[,HEX]>` | Aplica uno o varios colores. |
| `--brightness <0-100>` | Aplica brillo. |
| `--mode <modo>` | `static`, `off`, `breathing`, `rainbow`, `wave`, `gradient`, `comet` o `chase`. |
| `--hardware-mode <NOMBRE\|N>` | Activa un modo nativo ENE. |
| `--software-mode` | Vuelve al control por software. |
| `--all` | Aplica a todos los dispositivos activos. |
| `--save` | Guarda los cambios en `config.json`. |
| `--list-profiles` / `--save-profile` / `--profile` / `--delete-profile` | Gestión de perfiles. |
| `--register-startup run\|task` | Registra el inicio automático. |
| `--unregister-startup` | Quita el inicio automático. |

La X cierra la ventana a la bandeja. Para salir del todo: menú de la bandeja → **Salir**.

## Pantalla AIO y temperaturas

La CP3 aparece como **CP3 USB Device** (`1D6B:0112`) en un puerto COM. RGB-Lite la detecta y añade el badge **LCD 240×320**.

- **Imágenes**: se identifican por contenido, no solo por extensión; las fotos se envían como JPEG.
- **Vídeos**: se optimizan en segundo plano a 240×320/30 fps y H.264 con Media Foundation.
- **GIF**: los estáticos se envían como imagen; los animados se convierten a MP4.
- **Vista previa**: reproduce una secuencia corta para comprobar el encuadre.
- **Encuadre**: arrastra sobre la vista previa; **Centrar** vuelve al centro.
- **Temperaturas**: CPU AMD por PawnIO y GPU NVIDIA por NVAPI. Se pueden mover, rotar, cambiar de tamaño y poner en vertical u horizontal.
- **Actualización automática**: solo para imágenes fijas, cada 1/2/5/10/30 s. En vídeo/GIF las temperaturas quedan grabadas al enviar; reenviar reiniciaría la reproducción.

Si el COM3 se bloquea, usa **Reiniciar pantalla**; no hace falta desenchufar el AIO. Cierra CPS Display/CP3 mientras uses RGB-Lite para que no compitan por el puerto.

## Configuración

La configuración vive en `config.json`, junto al `.exe`:

- `config.json.tmp` y `config.json.broken` se usan para escritura atómica y recuperación.
- `profiles/` guarda perfiles portables.
- `aio/source.*` guarda el último medio enviado al LCD.
- `rgb-lite.log` rota a `rgb-lite.log.1` al superar 2 MB.

Plantilla completa: [`config.example.json`](config.example.json).

No hay secretos en el repositorio; `config.json`, perfiles, logs y medios personales están ignorados por Git.

## Pruebas y CI

```powershell
cargo fmt -- --check
cargo check --all-targets
cargo test
cargo build --release
```

- **62 tests** + 1 prueba manual de audio.
- CI de GitHub Actions en Windows: formato, comprobación, tests, release y artefacto.
- Guía de pruebas para terceros: [`TESTING.md`](TESTING.md).

## Roadmap

- [x] Protocolos nativos ENE, ITE9, MSI Mystic Light y SteelSeries.
- [x] Lienzo, zonas, LEDs, efectos, capas, perfiles y escenas.
- [x] API local y puente OpenRGB.
- [x] Editor de la AIO CP3 con imagen, vídeo, GIF y temperaturas.
- [x] Actualización automática de temperaturas en imágenes.
- [ ] **Temperaturas vivas sobre vídeo** mediante el canal OSD del CP3.
- [ ] Backend opcional de OpenRGB para dispositivos no soportados.
- [ ] Más familias de hardware (Corsair, Razer, Gigabyte, Logitech…).
- [ ] Firma de código y release firmada.
- [ ] Instalador MSI/MSIX además del ZIP portable.
- [ ] Capturas/demo animada propias para la documentación.

## Contribuir

1. Haz un fork y crea una rama:
   ```powershell
   git checkout -b feat/mi-mejora
   ```
2. Mantén el estilo y ejecuta:
   ```powershell
   cargo fmt
   cargo check --all-targets
   cargo test
   ```
3. Usa **Conventional Commits**:
   - `feat: ...`
   - `fix: ...`
   - `docs: ...`
   - `refactor: ...`
   - `test: ...`
   - `chore: ...`
4. Abre un Pull Request describiendo hardware, sistema y pasos para reproducir.

Para cambios de protocolos de hardware, incluye modelo exacto, VID/PID, log y evidencia de que el dispositivo lo acepta. No se aceptan protocolos sin validar.

## Contacto

- GitHub: [@4hPuch](https://github.com/4hPuch)
- Issues: [4hPuch/rgb-lite/issues](https://github.com/4hPuch/rgb-lite/issues)

## Licencia

Distribuido bajo licencia **MIT**. Consulta [`LICENSE`](LICENSE).

PawnIO (`PawnIOLib.dll`, `SmbusPIIX4.bin`, `AMDFamily17.bin`) es software independiente bajo **LGPL-2.1**; consulta [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) y `assets/pawnio/COPYING.LGPL-2.1`.

RGB-Lite no está afiliado a PCCOOLER, MSI, ASUS, NVIDIA, SteelSeries ni OpenRGB. Las marcas pertenecen a sus respectivos propietarios.
