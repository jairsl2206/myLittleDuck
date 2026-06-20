//! Movimiento de cursor con apariencia humana.
//!
//! La trayectoria es una curva Bézier cúbica con puntos de control desplazados
//! lateralmente (curva, no línea recta). Sobre el parámetro `t` se aplica un
//! easing (smoothstep) para que la velocidad acelere y desacelere de forma
//! natural. Se añaden jitter por paso, micro-pausas ocasionales y un posible
//! "overshoot" con corrección final.
//!
//! Las funciones puras (`bezier`, `smoothstep`, `step_count`) no tocan el SO y
//! están cubiertas por tests; el `MouseController` usa enigo para el input real.

use std::time::Duration;

use anyhow::Result;
use enigo::{Coordinate, Enigo, Mouse};
use log::{debug, trace};
use rand::Rng;

/// Easing smoothstep: 0->0, 1->1, con derivada 0 en los extremos.
/// Da arranque y frenado suaves (velocidad variable).
pub fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Punto de una Bézier cúbica para el parámetro `t` en [0, 1].
pub fn bezier(
    p0: (f64, f64),
    p1: (f64, f64),
    p2: (f64, f64),
    p3: (f64, f64),
    t: f64,
) -> (f64, f64) {
    let u = 1.0 - t;
    let w0 = u * u * u;
    let w1 = 3.0 * u * u * t;
    let w2 = 3.0 * u * t * t;
    let w3 = t * t * t;
    (
        w0 * p0.0 + w1 * p1.0 + w2 * p2.0 + w3 * p3.0,
        w0 * p0.1 + w1 * p1.1 + w2 * p2.1 + w3 * p3.1,
    )
}

/// Nº de pasos del muestreo en función de la distancia: más distancia, más pasos
/// (acotado para evitar movimientos eternos o instantáneos).
pub fn step_count(dist: f64) -> u32 {
    (dist / 8.0).clamp(12.0, 160.0) as u32
}

/// Calcula dos puntos de control desplazados perpendicularmente a la recta
/// inicio->fin, con magnitud y signo aleatorios, para curvar la trayectoria.
fn control_points<R: Rng>(
    start: (f64, f64),
    end: (f64, f64),
    rng: &mut R,
) -> ((f64, f64), (f64, f64)) {
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    let dist = (dx * dx + dy * dy).sqrt().max(1.0);
    // vector perpendicular unitario a la dirección de avance
    let (px, py) = (-dy / dist, dx / dist);
    let mag1 = rng.gen_range(-0.25..0.25) * dist;
    let mag2 = rng.gen_range(-0.25..0.25) * dist;
    let c1 = (start.0 + dx * 0.33 + px * mag1, start.1 + dy * 0.33 + py * mag1);
    let c2 = (start.0 + dx * 0.66 + px * mag2, start.1 + dy * 0.66 + py * mag2);
    (c1, c2)
}

/// Ejecuta el movimiento real del cursor (o lo simula en dry-run).
pub struct MouseController {
    dry_run: bool,
}

impl MouseController {
    /// Crea un controlador de mouse. Con `dry_run = true` registra los
    /// movimientos en el log sin enviar eventos reales al SO.
    pub fn new(dry_run: bool) -> Self {
        Self { dry_run }
    }

    /// Mueve el cursor de forma natural hacia un punto aleatorio de la pantalla.
    /// Con cierta probabilidad hace overshoot y luego corrige hacia el destino real.
    pub fn move_natural<R: Rng>(&self, enigo: &mut Enigo, rng: &mut R) -> Result<()> {
        // Posición y tamaño se leen vía Win32 (estable); enigo solo actúa el movimiento.
        let (w, h) = crate::windows::screen_size();
        let (sx, sy) = crate::windows::cursor_pos();
        let start = (sx as f64, sy as f64);

        // margen para no pegar el cursor a los bordes
        let margin = 0.05;
        let tx = rng.gen_range((w as f64 * margin)..(w as f64 * (1.0 - margin)));
        let ty = rng.gen_range((h as f64 * margin)..(h as f64 * (1.0 - margin)));

        let overshoot = rng.gen_bool(0.30);
        let primer_destino = if overshoot {
            (tx + rng.gen_range(-30.0..30.0), ty + rng.gen_range(-30.0..30.0))
        } else {
            (tx, ty)
        };

        self.glide(enigo, rng, start, primer_destino)?;

        if overshoot {
            // pequeña corrección final hacia el destino real
            self.glide(enigo, rng, primer_destino, (tx, ty))?;
        }
        Ok(())
    }

    /// Recorre una sola curva Bézier inicio->fin con easing, jitter y micro-pausas.
    fn glide<R: Rng>(
        &self,
        enigo: &mut Enigo,
        rng: &mut R,
        start: (f64, f64),
        end: (f64, f64),
    ) -> Result<()> {
        let (c1, c2) = control_points(start, end, rng);
        let dx = end.0 - start.0;
        let dy = end.1 - start.1;
        let dist = (dx * dx + dy * dy).sqrt();
        let steps = step_count(dist);
        debug!(
            "mouse: ({:.0},{:.0}) -> ({:.0},{:.0}) dist={:.0} pasos={}",
            start.0, start.1, end.0, end.1, dist, steps
        );

        for i in 0..=steps {
            let raw = i as f64 / steps as f64;
            let t = smoothstep(raw); // easing -> velocidad variable
            let (x, y) = bezier(start, c1, c2, end, t);

            if self.dry_run {
                trace!("[dry-run] move_mouse ({:.0},{:.0})", x, y);
            } else {
                enigo
                    .move_mouse(x as i32, y as i32, Coordinate::Abs)
                    .map_err(|e| anyhow::anyhow!("move_mouse: {e}"))?;
            }

            // jitter de tiempo por paso; micro-pausa ocasional (gesto humano)
            let base: u64 = rng.gen_range(4..12);
            let pause: u64 = if rng.gen_bool(0.04) {
                rng.gen_range(40..120)
            } else {
                base
            };
            std::thread::sleep(Duration::from_millis(pause));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoothstep_extremos_y_medio() {
        assert!((smoothstep(0.0) - 0.0).abs() < 1e-9);
        assert!((smoothstep(1.0) - 1.0).abs() < 1e-9);
        assert!((smoothstep(0.5) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn smoothstep_acotado_y_clamp() {
        for &t in &[-1.0, -0.1, 0.0, 0.3, 0.7, 1.0, 2.0] {
            let v = smoothstep(t);
            assert!((0.0..=1.0).contains(&v), "fuera de [0,1]: {v}");
        }
    }

    #[test]
    fn bezier_pasa_por_los_extremos() {
        let p0 = (0.0, 0.0);
        let p1 = (10.0, 50.0);
        let p2 = (90.0, -20.0);
        let p3 = (100.0, 100.0);
        let a = bezier(p0, p1, p2, p3, 0.0);
        let b = bezier(p0, p1, p2, p3, 1.0);
        assert!((a.0 - p0.0).abs() < 1e-9 && (a.1 - p0.1).abs() < 1e-9);
        assert!((b.0 - p3.0).abs() < 1e-9 && (b.1 - p3.1).abs() < 1e-9);
    }

    #[test]
    fn step_count_dentro_de_limites() {
        assert_eq!(step_count(0.0), 12);
        assert_eq!(step_count(10.0), 12); // por debajo del mínimo -> 12
        assert_eq!(step_count(100_000.0), 160); // por encima del máximo -> 160
        let mid = step_count(400.0);
        assert!((12..=160).contains(&mid));
    }
}
