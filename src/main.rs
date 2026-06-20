//! duck — simulador de presencia / anti-inactividad para Windows.
//!
//! Mueve el cursor de forma natural, alterna el foco entre ventanas y abre
//! Notepad durante un tiempo configurable. Es una utilidad de presencia: NO
//! daña ni modifica archivos del usuario.
//!
//! ## Arquitectura
//!
//! | Módulo      | Responsabilidad                                              |
//! |-------------|--------------------------------------------------------------|
//! | `mouse`     | Movimiento de cursor con curva Bézier y easing              |
//! | `windows`   | Navegación de ventanas y utilidades Win32                   |
//! | `docs`      | Apertura/cierre seguro de Notepad                           |
//! | `activity`  | Selección ponderada y ejecución de acciones + métricas      |
//! | `config`    | Parsing de CLI y validación de parámetros                   |
//! | `main`      | Bucle principal, Ctrl+C, detección de control del usuario   |
//!
//! ## Detección de control del usuario
//!
//! Duck mantiene `last_duck_pos`: la posición donde ÉL dejó el cursor por
//! última vez. Antes de cada acción y durante el sueño entre acciones se
//! compara la posición actual contra ese valor. Si la diferencia supera
//! `TAKEOVER_PX` píxeles, el usuario tomó el ratón y duck pausa toda
//! actividad. Reanuda automáticamente cuando el cursor lleva `IDLE_SECS`
//! segundos sin moverse.

mod activity;
mod config;
mod docs;
mod mouse;
mod windows;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::Parser;
use log::{info, warn};
use rand::{rngs::StdRng, Rng, SeedableRng};

use crate::activity::{pick_action, weighted_actions, Accion, Executor, Stats};
use crate::config::{Cli, Config};

/// Píxeles de desplazamiento mínimo del cursor para considerar que el usuario
/// tomó el control. Por debajo de este umbral se ignoran micro-temblores.
const TAKEOVER_PX: i32 = 10;

/// Segundos de cursor completamente quieto necesarios para que duck considere
/// al usuario inactivo y reanude la sesión.
const IDLE_SECS: u64 = 30;

fn main() -> Result<()> {
    // Logging con timestamp en milisegundos. Nivel por RUST_LOG (default: info).
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_timestamp_millis()
        .init();

    let cli = Cli::parse();
    let cfg = Config::from_cli(cli).context("configuración inválida")?;

    info!(
        "duck inicia · tiempo={}s · modo={:?} · intervalo={}–{}s · ventanas={} · documentos={} · escribir_texto={} · dry_run={}",
        cfg.tiempo,
        cfg.modo,
        cfg.intervalo_min,
        cfg.intervalo_max,
        !cfg.no_ventanas,
        !cfg.no_documentos,
        cfg.escribir_texto,
        cfg.dry_run,
    );
    if cfg.dry_run {
        info!("DRY-RUN activo: se registran las acciones sin ejecutar input real");
    }

    // RNG sembrado (reproducible con --seed) o por entropía del SO.
    let mut rng = match cfg.seed {
        Some(s) => {
            info!("seed={s}");
            StdRng::seed_from_u64(s)
        }
        None => StdRng::from_entropy(),
    };

    // enigo: backend de mouse/teclado del SO. Si falla aquí, no podemos operar.
    let mut enigo = enigo::Enigo::new(&enigo::Settings::default())
        .map_err(|e| anyhow::anyhow!("no se pudo inicializar enigo (¿target Windows?): {e}"))?;

    // Ctrl+C -> apagado limpio: solo marca la bandera; el bucle la observa.
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = Arc::clone(&stop);
        ctrlc::set_handler(move || {
            stop.store(true, Ordering::SeqCst);
        })
        .context("no se pudo instalar el handler de Ctrl+C")?;
    }

    let exec = Executor::new(&cfg);
    let mut actions = weighted_actions(&cfg);

    let start = Instant::now();
    let deadline = start + Duration::from_secs(cfg.tiempo);
    let mut stats = Stats::default();

    // Posición donde duck dejó el cursor por última vez. Cualquier desviación
    // por encima de TAKEOVER_PX indica que el usuario tomó el ratón.
    let mut last_duck_pos = crate::windows::cursor_pos();

    while Instant::now() < deadline && !stop.load(Ordering::SeqCst) {
        // ── Guard pre-acción ────────────────────────────────────────────────
        // Comparar posición actual con la que duck dejó. Si el usuario movió
        // el cursor (incluso durante la acción anterior), pausamos aquí.
        if !check_and_pause(&mut last_duck_pos, &stop, deadline) {
            break;
        }

        // ── Acción ─────────────────────────────────────────────────────────
        match pick_action(&actions, &mut rng) {
            Some(accion) => {
                stats.record(exec.run(accion, &mut enigo, &mut rng));

                // Actualizar baseline: duck dejó el cursor aquí.
                last_duck_pos = crate::windows::cursor_pos();

                // Si Notepad resultó no controlable, lo sacamos de la baraja.
                if accion == Accion::Documento && !exec.docs_disponibles() {
                    actions.retain(|(a, _)| *a != Accion::Documento);
                }
            }
            None => warn!("no hay acciones habilitadas"),
        }

        // Cortar antes de dormir si ya toca terminar.
        if stop.load(Ordering::SeqCst) || Instant::now() >= deadline {
            break;
        }

        // ── Sueño entre acciones ────────────────────────────────────────────
        // El sueño también detecta movimiento de cursor; actualiza last_duck_pos
        // al terminar (ya sea por tiempo cumplido o tras reanudar del usuario).
        let base = rng.gen_range(cfg.intervalo_min..=cfg.intervalo_max) as f64;
        let secs = (base * cfg.params.escala_intervalo).max(0.2);
        info!("durmiendo {secs:.1}s");
        if !interruptible_sleep(Duration::from_secs_f64(secs), &stop, deadline, &mut last_duck_pos) {
            break;
        }
    }

    let elapsed = start.elapsed();
    let motivo = if stop.load(Ordering::SeqCst) {
        "Ctrl+C"
    } else {
        "tiempo cumplido"
    };
    info!(
        "duck termina · motivo={} · acciones={} (mouse={} ventana={} documento={}) · omitidas={} · fallidas={} · duración={:.1}s",
        motivo,
        stats.total(),
        stats.mouse,
        stats.ventana,
        stats.documento,
        stats.omitidas,
        stats.fallidas,
        elapsed.as_secs_f64()
    );
    Ok(())
}

/// Compara la posición actual del cursor con `last_duck_pos`. Si el usuario
/// movió el cursor más de `TAKEOVER_PX` píxeles, llama a `wait_for_idle`.
///
/// Actualiza `*last_duck_pos` a la posición actual cuando el usuario vuelve
/// a estar inactivo. Devuelve `false` si el proceso debe terminar (Ctrl+C o
/// deadline), `true` si puede continuar ejecutando acciones.
fn check_and_pause(
    last_duck_pos: &mut (i32, i32),
    stop: &AtomicBool,
    deadline: Instant,
) -> bool {
    let now_pos = crate::windows::cursor_pos();
    let delta = (now_pos.0 - last_duck_pos.0)
        .abs()
        .max((now_pos.1 - last_duck_pos.1).abs());

    if delta >= TAKEOVER_PX {
        info!("usuario tomó el control (Δcursor={delta}px) · pausando duck...");
        if !wait_for_idle(stop, deadline) {
            return false;
        }
        info!("usuario inactivo · reanudando duck");
        *last_duck_pos = crate::windows::cursor_pos();
    }
    true
}

/// Duerme `total` en trozos de 100 ms vigilando el cursor.
///
/// Si el cursor se desplaza más de `TAKEOVER_PX` respecto a `last_duck_pos`,
/// llama a `wait_for_idle` y luego actualiza `*last_duck_pos`. El tiempo
/// consumido durante la pausa no se recupera (el deadline sigue siendo absoluto).
///
/// Devuelve `false` si el bucle principal debe terminar (Ctrl+C o deadline
/// alcanzado), `true` si el sueño se completó o se reanudó correctamente.
fn interruptible_sleep(
    total: Duration,
    stop: &AtomicBool,
    deadline: Instant,
    last_duck_pos: &mut (i32, i32),
) -> bool {
    let end = Instant::now() + total;
    let chunk = Duration::from_millis(100);
    // Usamos last_duck_pos como baseline inicial; cualquier desviación es del usuario.
    let mut last_pos = *last_duck_pos;

    loop {
        if stop.load(Ordering::SeqCst) || Instant::now() >= deadline {
            return false;
        }
        let now = Instant::now();
        if now >= end {
            *last_duck_pos = crate::windows::cursor_pos();
            return true;
        }
        std::thread::sleep(chunk.min(end.saturating_duration_since(now)));

        let pos = crate::windows::cursor_pos();
        let delta = (pos.0 - last_pos.0).abs().max((pos.1 - last_pos.1).abs());
        if delta >= TAKEOVER_PX {
            info!("usuario tomó el control (Δcursor={delta}px) · pausando duck...");
            if !wait_for_idle(stop, deadline) {
                return false;
            }
            info!("usuario inactivo · reanudando duck");
            let resumed_pos = crate::windows::cursor_pos();
            *last_duck_pos = resumed_pos;
            last_pos = resumed_pos;
            // El tiempo de pausa consumió (o superó) el sueño restante;
            // la próxima vuelta del loop devuelve true o ejecuta la acción.
        } else {
            last_pos = pos;
        }
    }
}

/// Espera a que el cursor lleve `IDLE_SECS` segundos completamente quieto.
///
/// Sondea cada 200 ms para no consumir CPU. Cualquier movimiento del cursor
/// reinicia el contador de inactividad. Devuelve `true` cuando el usuario
/// lleva suficiente tiempo inactivo, `false` si debe terminar (Ctrl+C o deadline).
fn wait_for_idle(stop: &AtomicBool, deadline: Instant) -> bool {
    let chunk = Duration::from_millis(200);
    let mut last_pos = crate::windows::cursor_pos();
    let mut quiet_since = Instant::now();

    loop {
        if stop.load(Ordering::SeqCst) || Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(chunk);
        let pos = crate::windows::cursor_pos();
        if pos != last_pos {
            // Cualquier movimiento reinicia el contador de 30 segundos.
            quiet_since = Instant::now();
            last_pos = pos;
        } else if quiet_since.elapsed() >= Duration::from_secs(IDLE_SECS) {
            return true;
        }
    }
}
