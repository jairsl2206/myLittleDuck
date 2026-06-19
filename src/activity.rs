//! Selección y ejecución de acciones.
//!
//! Decide qué hacer en cada iteración (mouse / ventana / documento) mediante una
//! elección ponderada por el modo, respetando los flags `--no-*`. El `Executor`
//! despacha a cada módulo y aísla los errores: un fallo puntual se registra y el
//! proceso continúa.

use anyhow::Result;
use log::{info, warn};
use rand::distributions::{Distribution, WeightedIndex};
use rand::Rng;

use crate::config::Config;
use crate::docs::Docs;
use crate::mouse::MouseController;
use crate::windows::WindowNav;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accion {
    Mouse,
    Ventana,
    Documento,
}

/// Lista de acciones disponibles con su peso, según config (respeta `--no-*`).
pub fn weighted_actions(cfg: &Config) -> Vec<(Accion, u32)> {
    let p = &cfg.params;
    // El mouse siempre está disponible (la lista nunca queda vacía).
    let mut v = vec![(Accion::Mouse, p.peso_mouse)];
    if !cfg.no_ventanas {
        v.push((Accion::Ventana, p.peso_ventana));
    }
    if !cfg.no_documentos {
        v.push((Accion::Documento, p.peso_doc));
    }
    v
}

/// Elige una acción según los pesos. `None` solo si la lista está vacía.
pub fn pick_action<R: Rng>(actions: &[(Accion, u32)], rng: &mut R) -> Option<Accion> {
    if actions.is_empty() {
        return None;
    }
    let weights: Vec<u32> = actions.iter().map(|(_, w)| *w).collect();
    let dist = WeightedIndex::new(&weights).ok()?;
    Some(actions[dist.sample(rng)].0)
}

/// Despacha cada acción al módulo correspondiente, aislando errores.
pub struct Executor {
    mouse: MouseController,
    nav: WindowNav,
    docs: Docs,
    movs_min: u32,
    movs_max: u32,
}

impl Executor {
    pub fn new(cfg: &Config) -> Self {
        Self {
            mouse: MouseController::new(cfg.dry_run),
            nav: WindowNav::new(cfg.dry_run),
            docs: Docs::new(cfg.dry_run, cfg.escribir_texto),
            movs_min: cfg.params.movs_min,
            movs_max: cfg.params.movs_max,
        }
    }

    /// Ejecuta una acción. Los errores se registran y NO se propagan: la sesión
    /// sigue aunque una acción concreta falle.
    pub fn run<R: Rng>(&self, accion: Accion, enigo: &mut enigo::Enigo, rng: &mut R) {
        let res: Result<()> = match accion {
            Accion::Mouse => {
                let n = rng.gen_range(self.movs_min..=self.movs_max);
                info!("acción: mouse ({n} movimiento(s))");
                (|| {
                    for _ in 0..n {
                        self.mouse.move_natural(enigo, rng)?;
                    }
                    Ok(())
                })()
            }
            Accion::Ventana => {
                info!("acción: ventana (cambio de foco)");
                self.nav.switch(enigo, rng)
            }
            Accion::Documento => {
                info!("acción: documento (notepad)");
                self.docs.open_notepad(enigo, rng)
            }
        };
        if let Err(e) = res {
            warn!("acción {accion:?} falló (continuo): {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Cli, Config};
    use rand::{rngs::StdRng, SeedableRng};

    fn cfg(no_ventanas: bool, no_documentos: bool) -> Config {
        Config::from_cli(Cli {
            tiempo: 60,
            intervalo_min: 5,
            intervalo_max: 30,
            modo: crate::config::Modo::Normal,
            no_ventanas,
            no_documentos,
            escribir_texto: false,
            seed: Some(1),
            dry_run: true,
        })
        .unwrap()
    }

    #[test]
    fn no_flags_desactivan_acciones() {
        let acciones = weighted_actions(&cfg(true, true));
        // Solo debe quedar Mouse.
        assert_eq!(acciones.len(), 1);
        assert_eq!(acciones[0].0, Accion::Mouse);
    }

    #[test]
    fn todas_las_acciones_por_defecto() {
        let acciones = weighted_actions(&cfg(false, false));
        assert_eq!(acciones.len(), 3);
    }

    #[test]
    fn pick_action_es_determinista_con_seed() {
        let acciones = weighted_actions(&cfg(false, false));
        let secuencia = |seed: u64| {
            let mut rng = StdRng::seed_from_u64(seed);
            (0..20)
                .map(|_| pick_action(&acciones, &mut rng).unwrap())
                .collect::<Vec<_>>()
        };
        // Misma semilla -> misma secuencia (reproducibilidad).
        assert_eq!(secuencia(42), secuencia(42));
    }

    #[test]
    fn pick_action_solo_devuelve_acciones_habilitadas() {
        let acciones = weighted_actions(&cfg(true, true)); // solo Mouse
        let mut rng = StdRng::seed_from_u64(7);
        for _ in 0..50 {
            assert_eq!(pick_action(&acciones, &mut rng), Some(Accion::Mouse));
        }
    }
}
