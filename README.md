# rgb-lite

Controlador RGB portátil para Windows, escrito en Rust: GUI nativa, bandeja del sistema y modo sin ventana para el inicio automático. Pensado como alternativa mínima a OpenRGB, con configuración **junto al `.exe`**.

## Qué hace

- Mezcla colores por zonas, brillo y modos estático, apagado, respiración y arcoíris.
- Controla dispositivos USB HID mediante `hidapi` y deja un backend SMBus/I2C modular preparado para PawnIO.
- Trae tres dispositivos simulados para probar todo sin hardware: 2 módulos DDR5 y un hub ARGB de 6 canales.
- Guarda perfiles, colores, brillo y preferencias en `config.json`, al lado del ejecutable. Nada de AppData ni registro para los datos de iluminación.
- Abre la GUI, se queda en la bandeja o aplica el estado y sale en milisegundos con `--apply --apply-exit`.
- Limita las escrituras por bus (30 ms por defecto) para que arrastrar un slider no inunde el HID o el I2C.
- Si falta PawnIO, HIDAPI falla o no hay dispositivos, avisa en la UI y en el log sin cerrar la aplicación.

## Requisitos

- Windows 10/11 x64.
- Rust estable 1.92 o superior con el toolchain MSVC (`rustup default stable-x86_64-pc-windows-msvc`).
- Visual Studio Build Tools con el componente **Desarrollo para el escritorio con C++** y Windows SDK. Hacen falta para `hidapi` y para enlazar cualquier binario.
- No hace falta Node, Python ni un runtime adicional: el binario es autocontenido.

## Compilar

```powershell
cargo build --release
```

El resultado queda en `target\release\rgb-lite.exe` y ronda los pocos MB gracias a `lto`, `strip` y `opt-level = "s"`.

Copia ese `.exe` a la carpeta que quieras. En el primer arranque se crea `config.json` a su lado. Si ejecutas con `cargo run`, la configuración aparece en `target\debug\config.json` porque el "lado del ejecutable" es el directorio de compilación.

## Uso

```text
rgb-lite.exe                              # GUI normal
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

## Arranque automático

La ventana **Inicio automático** ofrece dos métodos:

1. **Clave Run** (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`): no pide administrador. Suficiente para HID y mock.
2. **Tarea programada** con `schtasks /Create /SC ONLOGON /RL HIGHEST`: se crea una vez como administrador y luego arranca elevada sin UAC en cada inicio de sesión. Es lo que necesita SMBus.

Al activar un método se retira el otro para no lanzar dos instancias. El comando registrado es:

```text
"C:\ruta\rgb-lite.exe" --apply --tray
```

La tarea usa la API de línea de comandos de Task Scheduler (`schtasks.exe`) en vez de COM: crea el mismo objeto de Windows con mucho menos código y sin depender de interfaces COM que cambian entre versiones. El resultado y los errores se muestran en la UI y en `rgb-lite.log`.

## Configuración

Todo vive en `config.json`:

```json
{
  "version": 1,
  "min_write_interval_ms": 30,
  "startup": { "enabled": false, "method": "run" },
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
- `min_write_interval_ms`: 5 a 500. Súbelo si un hub pierde paquetes.
- `backend`: `mock`, `hid` (`vid`, `pid`, `report_id`) o `smbus` (`bus`, `address`).

Hay un archivo de ejemplo con un hub HID y una RAM SMBus en `config.example.json`. No se carga automáticamente: renómbralo a `config.json` o copia los perfiles.

El guardado es atómico (`config.json.tmp` + reemplazo). Si el JSON está roto, se conserva una copia en `config.json.broken` y la app arranca con valores por defecto en lugar de perder el archivo.

## Hardware

### USB HID

`src/hal/usb_hid.rs` implementa la enumeración y escritura HID. El paquete es una plantilla:

```text
[report_id, 0x01, zona, r, g, b, 0, ...]   (65 bytes)
```

Ajusta `REPORT_LEN`, `CMD_SET_ZONE` y el orden de campos al descriptor de tu controladora. El driver `src/drivers/hid_fan_hub.rs` documenta el punto de entrada. Sin un protocolo conocido no se hace *probing* a ciegas: solo se abren los VID/PID que estén en `config.json`.

### SMBus / I2C y PawnIO

Windows no permite SMBus desde user mode sin un driver firmado. **WinRing0 está bloqueado por Defender y no se usa.** El proyecto deja:

- El trait `SmbusTransport` (`hal/smbus.rs`).
- La detección real de `PawnIO.dll` / `PawnIO.sys` junto al `.exe` o en `System32`.
- Un adaptador scaffold que devuelve un error accionable mientras no exista el módulo SMBus concreto.
- La plantilla de driver RAM (`drivers/ram_i2c.rs`) que compone `[zona, r, g, b]` y puede probarse con un transporte simulado.

Pasos para completarlo:

1. Instala el driver PawnIO y coloca su DLL y el módulo SMBus adecuado.
2. Conecta las llamadas del módulo (`pawnio_open`, `pawnio_load`, `pawnio_execute`, `pawnio_close`) en `PawnIoSmbus`.
3. Ajusta dirección, registro y checksum al protocolo de tu módulo (ENE, Corsair, etc.). No escribas en 0x50–0x57: es SPD.
4. Ejecuta una vez como administrador o crea la tarea elevada.

Direcciones y protocolos son específicos de cada fabricante. No hay una dirección "estándar" segura para probar.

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

## Pruebas

```powershell
cargo test
```

15 pruebas cubren serialización, colores, throttle por bus, dispositivos mock, protocolos de plantilla y efectos. Para una prueba manual segura:

```powershell
cargo run -- --mock
```

## Logs

`rgb-lite.log` se escribe junto al ejecutable. En release no hay consola (`windows_subsystem = "windows"`), así que el log es la fuente de diagnóstico. `RUST_LOG=debug` aumenta el detalle; `RGB_LITE_CONFIG` y `RGB_LITE_LOG` permiten usar otras rutas.

## Límites conocidos

- El protocolo HID es una plantilla, no una base de datos de dispositivos. Añadir un equipo real requiere ajustar bytes.
- El transporte PawnIO está detectado pero no ejecuta módulos: es un scaffold seguro, no un driver terminado.
- Los efectos animados necesitan que el proceso siga vivo (`--tray` o GUI). `--apply --apply-exit` aplica un único fotograma.
- No hay instancia única: evita lanzar la GUI y el modo bandeja a la vez.
- La configuración se guarda junto al `.exe`; si instalas en `Program Files`, ese directorio no será escribible y verás el error en la UI/log.
