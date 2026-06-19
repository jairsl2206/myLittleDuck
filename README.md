# duck 🦆

[![build](https://github.com/jairsl2206/myLittleDuck/actions/workflows/build.yml/badge.svg)](https://github.com/jairsl2206/myLittleDuck/actions/workflows/build.yml)

Utilidad de **presencia / anti-inactividad** para Windows. Simula actividad
humana realista durante un tiempo configurable:

- **Mouse natural**: trayectorias en curva (Bézier cúbica) con easing, velocidad
  variable, micro-pausas y *overshoots* ocasionales. Nada de saltos lineales ni
  teletransporte del cursor.
- **Navegación de ventanas**: alterna el foco entre ventanas abiertas, mezclando
  al azar `SetForegroundWindow` (Win32) y `Alt+Tab`. Nunca cierra ni minimiza.
- **Documentos**: abre Notepad (documento nuevo), opcionalmente teclea lorem
  ipsum, y lo cierra **sin guardar**.

> **No daña ni modifica archivos del usuario.** No abre archivos existentes; el
> Notepad se cierra terminando el proceso que el propio `duck` lanzó, lo que
> descarta el contenido sin escribir nada a disco y sin diálogos de guardado.

Compila a un binario único `duck.exe` para `x86_64-pc-windows-msvc`, sin
dependencias de runtime (CRT enlazado estáticamente).

---

## Uso

```text
duck --tiempo <SEGUNDOS> [opciones]
```

| Flag | Alias | Default | Descripción |
|------|-------|---------|-------------|
| `--tiempo <SEG>` | `-t` | *(requerido)* | Duración total de la sesión, en segundos. |
| `--intervalo-min <SEG>` | | `5` | Pausa mínima entre acciones. |
| `--intervalo-max <SEG>` | | `30` | Pausa máxima entre acciones. |
| `--modo <suave\|normal\|intenso>` | | `normal` | Frecuencia/agresividad de las acciones. |
| `--no-ventanas` | | off | Desactiva el cambio de ventanas. |
| `--no-documentos` | | off | Desactiva la apertura de Notepad. |
| `--escribir-texto` | | off | Teclea lorem ipsum en Notepad (opt-in). Sin esto, solo abre/cierra. |
| `--seed <N>` | | — | Semilla para reproducibilidad (tiempos, trayectorias, decisiones). |
| `--dry-run` | | off | Registra las acciones sin ejecutar input real. Ideal para probar. |

El **modo** ajusta los pesos de cada acción y la escala de los intervalos:
`suave` (pausas largas, casi todo mouse), `normal` (equilibrado), `intenso`
(pausas cortas, más ventanas y documentos).

### Ejemplos

```sh
# 1 hora, comportamiento por defecto (modo normal, 5–30s entre acciones)
duck --tiempo 3600

# 30 min intenso, pausas cortas
duck -t 1800 --modo intenso --intervalo-min 2 --intervalo-max 8

# Solo mouse (sin tocar ventanas ni Notepad)
duck -t 600 --no-ventanas --no-documentos

# Con tecleo en Notepad y semilla reproducible
duck -t 900 --escribir-texto --seed 42

# Prueba en seco: ver qué haría, sin mover nada
duck -t 60 --dry-run
```

### Logging

Usa `log` + `env_logger` con timestamp. Controla el nivel con `RUST_LOG`:

```sh
set RUST_LOG=debug        # cmd.exe
$env:RUST_LOG="debug"     # PowerShell
duck -t 120 --dry-run
```

Niveles útiles: `info` (default, una línea por acción), `debug` (detalle de
trayectorias y ventanas), `trace` (cada punto del cursor en dry-run).

### Apagado

Termina limpio al cumplirse `--tiempo` o con **Ctrl+C** (interrumpe la espera en
curso y registra un resumen: motivo, nº de acciones y duración).

---

## Compilación

### En Windows (recomendado)

Requiere [Rust](https://rustup.rs) con el target MSVC (instalado por defecto en
Windows) y las *Build Tools* de Visual C++.

```sh
# build de release -> target\release\duck.exe
cargo build --release

# o forzando el target explícito (igual que en CI)
rustup target add x86_64-pc-windows-msvc
cargo build --release --target x86_64-pc-windows-msvc
# -> target\x86_64-pc-windows-msvc\release\duck.exe
```

El archivo [`.cargo/config.toml`](.cargo/config.toml) activa
`target-feature=+crt-static`, así el `.exe` es autónomo (no necesita el VC++
Redistributable).

### Tests

```sh
cargo test
```

Los tests cubren la lógica pura (Bézier, easing, validación de config,
selección de acciones determinista con semilla, generación de lorem). El input
real (mouse/teclado) y las llamadas Win32 no se testean automáticamente.

### Sin una máquina Windows: CI de GitHub Actions

El workflow [`.github/workflows/build.yml`](.github/workflows/build.yml) compila
y testea en un runner `windows-latest` y sube `duck.exe` como *artifact*
descargable en cada push (o ejecútalo manualmente con *workflow_dispatch*).

---

## Estructura

```
src/
├─ main.rs       # CLI, logging, RNG, Ctrl+C y bucle principal
├─ config.rs     # argumentos (clap), modos y Config validada
├─ activity.rs   # selección ponderada de acciones y despacho
├─ mouse.rs      # movimiento natural (Bézier + easing + overshoot)
├─ windows.rs    # enumerar/enfocar ventanas (Win32 + Alt+Tab)
└─ docs.rs       # abrir Notepad, teclear opcional, cerrar sin guardar
```

Cada acción está aislada: un fallo puntual se registra (`warn`) y la sesión
continúa, en vez de tumbar el proceso.

---

## Nota de uso

`duck` es una utilidad de presencia/anti-inactividad (en la línea de Caffeine o
Amphetamine). Está pensado para tu propia máquina o en contextos autorizados.
Por diseño no realiza ninguna acción destructiva.
