//! Selección y ejecución de acciones.
//!
//! Decide qué hacer en cada iteración (mouse / ventana / documento) mediante una
//! elección ponderada por el modo, respetando los flags `--no-*`. El `Executor`
//! despacha a cada módulo y aísla los errores: un fallo puntual se registra y el
//! proceso continúa.

use anyhow::Result;
use log::{debug, info, warn};
use rand::distributions::{Distribution, WeightedIndex};
use rand::Rng;

use crate::config::Config;
use crate::docs::{DocOutcome, Docs};
use crate::mouse::MouseController;
use crate::windows::WindowNav;

/// Tipo de acción que duck puede ejecutar en cada iteración del bucle principal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accion {
    /// Mover el cursor siguiendo una curva Bézier con easing natural.
    Mouse,
    /// Navegar entre ventanas (foco, Alt+Tab, scroll, minimizar/maximizar).
    Ventana,
    /// Abrir Notepad brevemente y cerrarlo sin guardar nada.
    Documento,
}

/// Resultado de ejecutar una acción, para que el bucle lleve métricas precisas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// La acción se realizó.
    Done(Accion),
    /// La acción se omitió a propósito (p. ej. Notepad no controlable).
    Skipped(Accion),
    /// La acción falló (error aislado, la sesión continúa).
    Failed(Accion),
}

/// Conteo acumulado de acciones para el resumen final.
#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub mouse: u64,
    pub ventana: u64,
    pub documento: u64,
    pub omitidas: u64,
    pub fallidas: u64,
}

impl Stats {
    /// Incorpora el resultado de una acción.
    pub fn record(&mut self, o: Outcome) {
        match o {
            Outcome::Done(Accion::Mouse) => self.mouse += 1,
            Outcome::Done(Accion::Ventana) => self.ventana += 1,
            Outcome::Done(Accion::Documento) => self.documento += 1,
            Outcome::Skipped(_) => self.omitidas += 1,
            Outcome::Failed(_) => self.fallidas += 1,
        }
    }

    /// Total de acciones efectivamente realizadas (excluye omitidas/fallidas).
    pub fn total(&self) -> u64 {
        self.mouse + self.ventana + self.documento
    }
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
    /// Crea un `Executor` listo para operar según la configuración dada.
    /// Inicializa los tres sub-controladores (mouse, ventanas, documentos).
    pub fn new(cfg: &Config) -> Self {
        Self {
            mouse: MouseController::new(cfg.dry_run),
            nav: WindowNav::new(cfg.dry_run),
            docs: Docs::new(cfg.dry_run, cfg.escribir_texto),
            movs_min: cfg.params.movs_min,
            movs_max: cfg.params.movs_max,
        }
    }

    /// `true` mientras la acción de documentos siga siendo viable. El bucle puede
    /// consultarlo para no insistir con una acción ya desactivada.
    pub fn docs_disponibles(&self) -> bool {
        self.docs.disponible()
    }

    /// Ejecuta una acción. Los errores se registran y NO se propagan: la sesión
    /// sigue aunque una acción concreta falle. Devuelve el `Outcome` para métricas.
    pub fn run<R: Rng>(
        &self,
        accion: Accion,
        enigo: &mut enigo::Enigo,
        rng: &mut R,
    ) -> Outcome {
        match accion {
            Accion::Mouse => {
                let n = rng.gen_range(self.movs_min..=self.movs_max);
                info!("acción: mouse ({n} movimiento(s))");
                let res: Result<()> = (|| {
                    for _ in 0..n {
                        self.mouse.move_natural(enigo, rng)?;
                    }
                    Ok(())
                })();
                Self::map(accion, res)
            }
            Accion::Ventana => {
                info!("acción: ventana (cambio de foco)");
                Self::map(accion, self.nav.switch(enigo, rng))
            }
            Accion::Documento => {
                // Si ya sabemos que Notepad no es controlable, no hacemos nada
                // intrusivo (ni log de "acción") para no ensuciar la salida.
                if !self.docs.disponible() {
                    debug!("documento omitido (notepad no controlable)");
                    return Outcome::Skipped(accion);
                }
                info!("acción: documento (notepad)");
                match self.docs.open_notepad(enigo, rng) {
                    Ok(DocOutcome::Unsupported) => Outcome::Skipped(accion),
                    Ok(_) => Outcome::Done(accion),
                    Err(e) => {
                        warn!("acción {accion:?} falló (continuo): {e:#}");
                        Outcome::Failed(accion)
                    }
                }
            }
        }
    }

    /// Traduce un `Result` de acción simple a `Outcome`, registrando el error.
    fn map(accion: Accion, res: Result<()>) -> Outcome {
        match res {
            Ok(()) => Outcome::Done(accion),
            Err(e) => {
                warn!("acción {accion:?} falló (continuo): {e:#}");
                Outcome::Failed(accion)
            }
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
