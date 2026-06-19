//! duck — simulador de presencia / anti-inactividad para Windows.
//!
//! Mueve el cursor de forma natural, alterna el foco entre ventanas y abre
//! Notepad durante un tiempo configurable. Es una utilidad de presencia: NO
//! daña ni modifica archivos del usuario.
//!
//! Arquitectura: un módulo por comportamiento (`mouse`, `windows`, `docs`),
//! la selección/ejecución de acciones en `activity`, y la configuración en
//! `config`. Este `main` cablea todo: CLI, logging, RNG, Ctrl+C y el bucle.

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

use crate::activity::{pick_action, weighted_actions, Executor};
use crate::config::{Cli, Config};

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
    let actions = weighted_actions(&cfg);

    let start = Instant::now();
    let deadline = start + Duration::from_secs(cfg.tiempo);
    let mut n_acciones: u64 = 0;

    while Instant::now() < deadline && !stop.load(Ordering::SeqCst) {
        match pick_action(&actions, &mut rng) {
            Some(accion) => {
                exec.run(accion, &mut enigo, &mut rng);
                n_acciones += 1;
            }
            None => warn!("no hay acciones habilitadas"),
        }

        // Intervalo aleatorio escalado por el modo; mínimo 0.2s para no spamear.
        let base = rng.gen_range(cfg.intervalo_min..=cfg.intervalo_max) as f64;
        let secs = (base * cfg.params.escala_intervalo).max(0.2);
        info!("durmiendo {secs:.1}s");
        // Dormir en trozos cortos para reaccionar a Ctrl+C y al deadline.
        if !interruptible_sleep(Duration::from_secs_f64(secs), &stop, deadline) {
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
        "duck termina · motivo={} · acciones={} · duración={:.1}s",
        motivo,
        n_acciones,
        elapsed.as_secs_f64()
    );
    Ok(())
}

/// Duerme `total` en trozos de 100ms. Devuelve `false` si debe interrumpirse
/// (bandera de stop activada o deadline alcanzado), `true` si completó el sueño.
fn interruptible_sleep(total: Duration, stop: &AtomicBool, deadline: Instant) -> bool {
    let end = Instant::now() + total;
    let chunk = Duration::from_millis(100);
    loop {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        if now >= end {
            return true;
        }
        std::thread::sleep(chunk.min(end.saturating_duration_since(now)));
    }
}
