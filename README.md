# rgb-lite

Controlador RGB portátil para Windows en Rust: GUI nativa, bandeja del sistema y modo sin ventana para el inicio automático. Usa **OpenRGB** (si está instalado) para hablar con hardware real y mantiene backends HID/SMBus propios como plantillas. La configuración vive **junto al `.exe`**.

## Qué hace

- Detecta hardware real a través del servidor SDK de OpenRGB y lo muestra con sus zonas: placa, teclado, GPU, RAM, etc.
- Si OpenRGB no está ejecutándose, puede arrancarlo solo en modo servidor minimizado.
- Mezcla colores por zona, brillo y modos estático, apagado, respiración y arcoíris.
- Controla dispositivos USB HID mediante `hidapi` y deja un backend SMBus/I2C modular preparado para PawnIO.
- Trae tres dispositivos simulados para probar todo sin hardware: 2 módulos DDR5 y un hub ARGB de 6 canales.
- Guarda perfiles, colores, brillo y preferencias en `config.json`, al lado del ejecutable. Nada de AppData ni registro para los datos de iluminación.
- Abre la GUI, se queda en la bandeja o aplica el estado y sale con `--apply --apply-exit`.
- Limita las escrituras por bus (30 ms por defecto) para que arrastrar un slider no inunde el HID, el I2C o el servidor OpenRGB.
- Si falta OpenRGB, PawnIO o HIDAPI, avisa en la UI y en el log sin cerrar la aplicación.

Probado en: **MSI MAG B650 Tomahawk WiFi**, **ASUS ROG STRIX RTX 4070 Ti** y **SteelSeries Apex Pro TKL Gen 3**. Las **G.Skill Trident Z5 RGB** aparecen cuando OpenRGB puede cargar PawnIO, es decir, ejecutando elevado.

## Requisitos

- Windows 10/11 x64.
- Rust estable 1.92 o superior con el toolchain MSVC (`rustup default stable-x86_64-pc-windows-msvc`).
- Visual Studio Build Tools con **Desarrollo para el escritorio con C++** y Windows SDK. Hacen falta para `hidapi` y para enlazar.
- **Opcional pero recomendado:** OpenRGB instalado (`C:\Program Files\OpenRGB`). Sin él puedes usar `--mock` o definir perfiles HID/SMBus a mano.

## Compilar

```powershell
cargo build --release
```

El resultado queda en `target\release\rgb-lite.exe` y ronda los pocos MB gracias a `lto`, `strip` y `opt-level = "s"`.

Copia ese `.exe` a la carpeta que quieras. En el primer arranque se crea `config.json` a su lado. Si ejecutas con `cargo run`, la configuración aparece en `target\debug\config.json` porque el "lado del ejecutable" es el directorio de compilación.

## Uso

```text
rgb-lite.exe                              # GUI y detección real
rgb-lite.exe --mock                       # GUI con hardware simulado
rgb-lite.exe --apply --apply-exit         # aplica config.json y sale
rgb-lite.exe --apply --tray               # aplica y queda en la bandeja
rgb-lite.exe --mock --apply --tray        # bandeja con dispositivos simulados
rgb-lite.exe --register-startup run       # inicio automático por clave Run
rgb-lite.exe --register-startup task      # inicio elevado por tarea programada
rgb-lite.exe --unregister-startup
```

| Bandera | Efecto |
| --- | --- |
| `--apply` | Carga `config.json`, detecta hardware y aplica. Sin `--tray` termina al acabar. |
| `--apply-exit` | Fuerza la salida incluso si también se pasó `--tray`. |
| `--tray` | Queda residente en la bandeja sin ventana. Implica aplicar. |
| `--mock` | Sustituye el hardware real por los dispositivos simulados. |
| `--register-startup run\|task` | Registra el inicio automático y sale, salvo que se combine con `--apply`/`--tray`. |
| `--unregister-startup` | Quita clave Run y tarea programada. |

La GUI se cierra a la bandeja con la X. Para salir de verdad: menú de la bandeja, **Salir** (o `--apply-exit` en modo headless).

En modo `--mock` se guardan los perfiles simulados en `config.json`; es intencionado para probar persistencia. Puedes borrarlos editando el archivo.

## Hardware real con OpenRGB

`rgb-lite` implementa el protocolo SDK de OpenRGB (TCP 6742, versión 5) y reutiliza su detección. Así aparecen de inmediato los dispositivos que OpenRGB ya soporta sin reimplementar cada fabricante.

- Al abrir la GUI, si el servidor no está activo, se lanza `OpenRGB.exe --server --startminimized --noautoconnect`.
- Se espera a que el número de dispositivos se estabilice y se enumeran zonas y LEDs.
- Cada cambio de color envía `SetCustomMode` y `UpdateLEDs` al controlador correspondiente.
- Los dispositivos nuevos se añaden a `config.json` al pulsar **Guardar y aplicar**.
- Si una zona está apagada, se le asigna una paleta suave de reserva para que puedas ver el cambio.

Puedes desactivar esta integración en `config.json`:

```json
"openrgb": {
  "enabled": false,
  "auto_start": false,
  "host": "127.0.0.1",
  "port": 6742,
  "exe_path": null
}
```

Notas:

- **RAM y GPU por SMBus:** necesitan que OpenRGB pueda cargar PawnIO. La forma estable es ejecutar `rgb-lite` como administrador o crear la **tarea programada elevada**; esa tarea arranca también OpenRGB con privilegios y sin UAC.
- Si ya hay un OpenRGB abierto **sin elevación**, rgb-lite se conecta a ese servidor y no verá la RAM. Ciérralo desde su bandeja y vuelve a abrir rgb-lite como administrador (OpenRGB se iniciará de nuevo con permisos).
- OpenRGB se queda ejecutándose en segundo plano después de que rgb-lite salga. Es su servidor; ciérralo desde su bandeja si no lo quieres.
- No uses a la vez MSI Center, SteelSeries GG u otro software que también controle las luces del mismo dispositivo. Pueden pelearse por el control.
- Si OpenRGB está abierto pero sin servidor SDK, rgb-lite no puede usarlo. Activa el servidor en OpenRGB o ciérralo y deja que rgb-lite lo arranque.

### Si no quieres usar OpenRGB

Los backends nativos siguen disponibles:

- **USB HID** (`hal/usb_hid.rs`): enumeración y escritura con un paquete de plantilla `[report_id, cmd, zona, r, g, b, ...]`. Ajusta `REPORT_LEN` y `CMD_SET_ZONE` al descriptor de tu controladora.
- **SMBus/I2C** (`hal/smbus.rs` y `drivers/ram_i2c.rs`): trait `SmbusTransport`, detección de PawnIO y driver RAM de plantilla. El adaptador PawnIO devuelve un error accionable hasta que conectes el módulo SMBus concreto; **no se usa WinRing0**.
- Sin perfiles HID/SMBus ni OpenRGB, la app no inventa hardware: muestra el estado vacío y sugiere `--mock`.

## Arranque automático

La ventana **Inicio automático** ofrece dos métodos:

1. **Clave Run** (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`): no pide administrador. Suficiente para HID, OpenRGB ya elevado y mock.
2. **Tarea programada** con `schtasks /Create /SC ONLOGON /RL HIGHEST`: se crea una vez como administrador y luego arranca elevada sin UAC en cada inicio de sesión. Es la opción recomendada si quieres RAM/GPU vía SMBus, porque el OpenRGB que arranca hereda la elevación.

Al activar un método se retira el otro para no lanzar dos instancias. El comando registrado es:

```text
"C:\ruta\rgb-lite.exe" --apply --tray
```

La tarea usa `schtasks.exe` en vez de COM: crea el mismo objeto de Windows con mucho menos código y sin depender de interfaces COM que cambian entre versiones. El resultado y los errores se muestran en la UI y en `rgb-lite.log`.

## Configuración

Todo vive en `config.json`:

```json
{
  "version": 1,
  "min_write_interval_ms": 30,
  "startup": { "enabled": false, "method": "run" },
  "openrgb": {
    "enabled": true,
    "auto_start": true,
    "host": "127.0.0.1",
    "port": 6742,
    "exe_path": null
  },
  "last_device": null,
  "devices": [
    {
      "id": "mock-hub-0",
      "name": "Hub ARGB 6 canales (simulado)",
      "enabled": true,
      "backend": { "kind": "mock" },
      "zones": [
        { "name": "Canal 1", "color": "#FF3B30", "brightness": 80, "mode": "static" }
      ]
    }
  ]
}
```

- `color`: `#RRGGBB`.
- `brightness`: 0 a 100.
- `mode`: `static`, `off`, `breathing` o `rainbow`.
- `min_write_interval_ms`: 5 a 500. Súbelo si un bus pierde paquetes.
- `backend`: `mock`, `hid` (`vid`, `pid`, `report_id`), `smbus` (`bus`, `address`) u `openrgb` (se redescubre en cada arranque).
- `openrgb.exe_path`: ruta explícita si OpenRGB no está en las ubicaciones habituales.

Hay un archivo de ejemplo con un hub HID, una RAM SMBus y la sección OpenRGB en `config.example.json`. No se carga automáticamente: renómbralo a `config.json` o copia los perfiles.

El guardado es atómico (`config.json.tmp` + reemplazo). Si el JSON está roto, se conserva una copia en `config.json.broken` y la app arranca con valores por defecto en lugar de perder el archivo.

## Arquitectura

```text
src/
├── main.rs              # CLI, logging, ruta headless/GUI
├── cli.rs               # clap
├── controller.rs        # estado compartido, perfiles y guardado
├── config/
│   ├── schema.rs        # serde de config.json
│   └── startup.rs       # Run key y tarea programada
├── hal/
│   ├── mod.rs           # RgbDevice, ColorRgb, ZoneState, errores
│   ├── bus_manager.rs   # mutex por bus + rate limit
│   ├── usb_hid.rs       # hidapi
│   ├── smbus.rs         # trait SMBus + PawnIO scaffold
│   ├── openrgb.rs       # cliente SDK, parser y dispositivo OpenRGB
│   └── mock_device.rs   # DDR5 x2 + hub ARGB
├── drivers/
│   ├── mod.rs           # descubrimiento y escritura
│   ├── ram_i2c.rs       # plantilla de protocolo RAM
│   └── hid_fan_hub.rs   # plantilla de hub HID
├── engine/
│   ├── mod.rs           # color efectivo (estático/respiración/arcoíris)
│   └── animator.rs      # hilo de 25 fps que se duerme si no hay efectos
└── ui/
    ├── tray.rs          # icono, menú y bucle Win32 headless
    └── window.rs        # editor egui
```

Concurrencia y seguridad:

- Cada dispositivo está detrás de `Arc<parking_lot::Mutex<Box<dyn RgbDevice>>>`.
- Cada bus tiene su propio mutex y su intervalo mínimo; dos buses no se bloquean entre sí.
- Todas las escrituras pasan por el hilo del animador, así la UI nunca se queda esperando a un HID lento.
- Estático y apagado no generan tráfico periódico: el hilo se despierta solo con cambios. Respiración y arcoíris usan ~25 fps con el límite del bus.
- Los errores de escritura se registran una vez por dispositivo/zona y se reintentan sin inundar el log.
- La conexión OpenRGB se reintenta una vez por escritura si se cae el socket.

## Pruebas

```powershell
cargo test
```

17 pruebas cubren serialización, colores, throttle por bus, dispositivos mock, protocolos de plantilla, efectos y lectura de strings del SDK. Para una prueba manual segura:

```powershell
cargo run -- --mock
```

Para la prueba real, cierra OpenRGB y ejecuta `cargo run --`; rgb-lite lo arrancará y mostrará tus dispositivos.

## Logs

`rgb-lite.log` se escribe junto al ejecutable. En release no hay consola (`windows_subsystem = "windows"`), así que el log es la fuente de diagnóstico. `RUST_LOG=debug` aumenta el detalle; `RGB_LITE_CONFIG` y `RGB_LITE_LOG` permiten usar otras rutas. El log incluye la versión de protocolo OpenRGB negociada y los dispositivos detectados.

## Límites conocidos

- OpenRGB es la vía práctica para hardware real; sin él, los drivers nativos son plantillas que hay que adaptar.
- El transporte PawnIO nativo está detectado pero no ejecuta módulos: es un scaffold seguro. Para SMBus se usa el que ya trae OpenRGB.
- RAM y GPU pueden requerir ejecutar como administrador o la tarea elevada. Sin elevación, OpenRGB puede mostrar solo los dispositivos HID.
- Los efectos animados necesitan que el proceso siga vivo (`--tray` o GUI). `--apply --apply-exit` aplica un único fotograma.
- OpenRGB se queda en segundo plano tras aplicar; ocupa su propia memoria fuera del proceso de rgb-lite.
- No hay instancia única: evita lanzar la GUI y el modo bandeja a la vez.
- La configuración se guarda junto al `.exe`; si instalas en `Program Files`, ese directorio no será escribible y verás el error en la UI/log.
