# Avisos de terceros

## PawnIO

`assets/pawnio/PawnIOLib.dll`, `assets/pawnio/SmbusPIIX4.bin` y
`assets/pawnio/AMDFamily17.bin` proceden de **PawnIO**
(<https://pawnio.eu>, <https://github.com/namazso/PawnIO.Modules>).

- Copyright (C) 2023-2026 namazso y colaboradores.
- Licencia: GNU Lesser General Public License, versión 2.1 o posterior.
- Texto completo: `assets/pawnio/COPYING.LGPL-2.1`.

El driver del kernel `PawnIO.sys` **no** se distribuye dentro de este
ejecutable: debe instalarse una vez con el instalador oficial de PawnIO. rgb-lite
solo incluye el runtime de usuario y el módulo SMBus PIIX4 que se cargan en ese
driver.

## Otros componentes

- **hidapi** (Rust bindings): licencia MIT.
- **egui / eframe**: licencia MIT o Apache-2.0.
- **tray-icon**: licencia MIT o Apache-2.0.
- **clap**: licencia MIT o Apache-2.0.
- **serde / serde_json / tracing**: licencia MIT o Apache-2.0.
- **windows-rs**: licencia MIT o Apache-2.0.
- **fontdue**: licencia MIT o Apache-2.0 (para el texto de temperaturas).

Ningún código de OpenRGB se enlaza ni se ejecuta. Los protocolos ENE, MSI,
SteelSeries e ITE9 se implementaron en Rust a partir de documentación pública y
del comportamiento observable del hardware. La secuencia del búfer de efecto
ENE de las GPU ASUS se contrastó con el proyecto independiente **frugalRGB**
(<https://github.com/emaspa/frugalRGB>, GPL-3.0); no se copió código, solo se
verificó el orden de registros documentado.
