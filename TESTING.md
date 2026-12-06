# Guía para probar RGB-Lite

Versión de referencia: **0.15.15**

Paquete: `dist\rgb-lite-0.15.15-portable.zip`

## 1. Preparar el equipo

- Windows 10/11 de 64 bits.
- Descomprimir el ZIP en una carpeta propia, por ejemplo `C:\RGB-Lite-test`.
  - No hace falta instalador.
  - Evita `Program Files`, porque la app guarda `config.json` junto al `.exe`.
- Cerrar cualquier otro programa que use los mismos dispositivos:
  - RGB-Lite anterior.
  - OpenRGB.
  - MSI Center / Mystic Light.
  - SteelSeries GG.
  - CPS Display / CP3.
- Para la RAM y la temperatura de CPU AMD hace falta **PawnIO** instalado y aceptar el UAC.
- Para temperatura de GPU hace falta una NVIDIA con driver estándar.
- Para el LCD hace falta la CP3/DS360 conectada por USB.

## 2. Primera prueba sin hardware

Abrir una PowerShell en la carpeta y ejecutar:

```powershell
.\rgb-lite.exe --version
.\rgb-lite.exe --mock
```

Comprobar:

- La ventana abre sin quedarse en la pantalla de carga.
- Aparecen los 7 componentes simulados.
- Se puede cambiar color, brillo, modo y velocidad.
- Funcionan perfiles, escenas, deshacer/rehacer y ajustes.
- **Pantalla AIO** abre y muestra el logo de ejemplo.
- Se puede cargar una imagen, un MP4 y un GIF.
- El vídeo/GIF se reproduce en la vista previa.
- Se puede arrastrar la imagen y el texto de temperaturas.
- Se puede cambiar tamaño, rotación y disposición de temperaturas.
- **Enviar** está deshabilitado sin contenido cargado.

## 3. Prueba con hardware real

Cerrar la instancia `--mock` y abrir:

```powershell
.\rgb-lite.exe
```

Aceptar el UAC. Comprobar:

- Detecta los dispositivos reales (placa, GPU, RAM, teclado, LCD).
- El badge **LCD 240×320** aparece si la CP3 está conectada.
- Se puede cambiar el color de cada zona y aplicar a todos.
- Los efectos no parpadean ni dejan zonas bloqueadas.
- El perfil se guarda al cerrar y se recupera al abrir.
- **Pantalla AIO**:
  - Enviar una imagen.
  - Enviar un vídeo MP4.
  - Enviar un GIF animado.
  - Probar **Ajustar**, **Rellenar** y **Estirar**.
  - Arrastrar para encuadrar y usar **Centrar**.
  - Activar temperaturas CPU/GPU.
  - Cambiar tamaño, rotación y disposición.
  - Mover el texto y comprobar que el tamaño no cambia al moverlo.
  - Probar **Actualizar LCD** en 2 s con una imagen fija.
- Cerrar la ventana a la bandeja y comprobar que la actualización automática sigue con una imagen fija.
- Abrir desde la bandeja y comprobar que el estado se conserva.

## 4. Casos de error

- Pulsar **Enviar** sin haber cargado nada: debe estar deshabilitado o avisar, nunca quedarse en “Trabajando…”.
- Abrir CPS Display y luego intentar enviar desde RGB-Lite: debe avisar del puerto ocupado y no quedarse colgado.
- Usar **Reiniciar pantalla** si el COM3 no responde.
- Probar un archivo no soportado: debe mostrar un error claro, no cerrar la app.

## 5. Qué enviar como informe

- Modelo exacto de placa, GPU, RAM, teclado y AIO.
- Versión de Windows.
- `rgb-lite --version`.
- `rgb-lite.log` de la carpeta del `.exe`.
- `config.json` **sin tokens ni datos personales**.
- Capturas o vídeo del fallo.
- Si un dispositivo no se detecta: VID/PID del Administrador de dispositivos.

## 6. Limitaciones conocidas

- La actualización automática de temperaturas cada 1/2/5 s solo se aplica a **imágenes fijas**.
- En vídeo/GIF las temperaturas quedan grabadas al enviar; para cambiarlas hay que reenviar y el vídeo se reinicia.
- La temperatura de CPU requiere AMD Zen, PawnIO y ejecución elevada.
- La temperatura de GPU requiere NVIDIA.
- El LCD validado es la CP3/PCCOOLER DS360; otras AIO no están soportadas.
- No ejecutar a la vez con MSI Center, SteelSeries GG, OpenRGB o CPS Display sobre los mismos dispositivos.

## 7. Plantilla de informe

```text
Equipo:
Windows:
Versión RGB-Lite:
Modo: mock / hardware
Dispositivos detectados:
Qué probé:
Qué esperaba:
Qué pasó:
Se reproduce siempre / a veces:
Log adjunto: sí/no
Captura adjunta: sí/no
```
