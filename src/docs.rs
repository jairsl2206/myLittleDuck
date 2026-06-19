//! Apertura de documentos de texto (Notepad), de forma inofensiva.
//!
//! Flujo: lanzar `notepad.exe` (documento NUEVO sin título) -> opcionalmente
//! teclear lorem ipsum -> cerrar.
//!
//! El cierre se hace matando el proceso que NOSOTROS lanzamos (`child.kill()`).
//! Esto descarta el contenido sin mostrar el diálogo "¿Guardar?" y, sobre todo,
//! sin escribir ningún archivo a disco. Nunca se abren ni modifican archivos
//! existentes del usuario.
//!
//! Seguridad del tecleo: antes de escribir comprobamos que la ventana en
//! foreground pertenece a NUESTRO proceso de Notepad (comparando PID). Si el
//! usuario cambió de ventana, se omite el tecleo para no escribir en otro sitio.

use std::process::{Child, Command};
use std::time::Duration;

use anyhow::{Context, Result};
use log::{debug, warn};
use rand::Rng;

/// Frases inocuas para el tecleo opcional.
const LOREM: &[&str] = &[
    "Lorem ipsum dolor sit amet, consectetur adipiscing elit.",
    "Sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.",
    "Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris.",
    "Duis aute irure dolor in reprehenderit in voluptate velit esse.",
    "Excepteur sint occaecat cupidatat non proident, sunt in culpa qui officia.",
];

/// Construye un texto de `n` frases lorem ipsum (función pura, testeable).
pub fn lorem(n: usize) -> String {
    let mut s = String::new();
    for i in 0..n {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(LOREM[i % LOREM.len()]);
    }
    s
}

/// Abre/cierra Notepad. `escribir_texto` activa el tecleo opcional.
pub struct Docs {
    dry_run: bool,
    escribir_texto: bool,
}

impl Docs {
    pub fn new(dry_run: bool, escribir_texto: bool) -> Self {
        Self {
            dry_run,
            escribir_texto,
        }
    }

    pub fn open_notepad<R: Rng>(&self, enigo: &mut enigo::Enigo, rng: &mut R) -> Result<()> {
        if self.dry_run {
            debug!(
                "[dry-run] abrir notepad{}",
                if self.escribir_texto {
                    " + teclear lorem + cerrar sin guardar"
                } else {
                    " + cerrar"
                }
            );
            return Ok(());
        }

        let mut child: Child = Command::new("notepad.exe")
            .spawn()
            .context("no se pudo lanzar notepad.exe")?;
        let pid = child.id();
        debug!("notepad lanzado (pid={pid})");

        // Esperar a que la ventana esté lista para recibir input.
        std::thread::sleep(Duration::from_millis(rng.gen_range(600..1200)));

        if self.escribir_texto {
            // SEGURIDAD: teclear solo si el foreground es nuestro notepad.
            let fg = crate::windows::foreground_pid();
            if fg == pid {
                let texto = lorem(rng.gen_range(2..=4));
                debug!("tecleando {} caracteres en notepad", texto.len());
                if let Err(e) = type_humanlike(enigo, rng, &texto) {
                    warn!("fallo tecleando en notepad (continuo): {e}");
                }
            } else {
                warn!(
                    "el foreground (pid={fg}) no es nuestro notepad (pid={pid}); omito el tecleo por seguridad"
                );
            }
        }

        // Pequeña pausa de "lectura" antes de cerrar.
        std::thread::sleep(Duration::from_millis(rng.gen_range(500..1500)));

        // Cerrar = matar NUESTRO proceso: descarta sin diálogo y sin tocar disco.
        match child.kill() {
            Ok(()) => {
                let _ = child.wait();
                debug!("notepad cerrado (pid={pid})");
            }
            Err(e) => warn!("no se pudo cerrar notepad (pid={pid}): {e}"),
        }
        Ok(())
    }
}

/// Teclea carácter a carácter con pausas variables (ritmo humano).
fn type_humanlike<R: Rng>(enigo: &mut enigo::Enigo, rng: &mut R, text: &str) -> Result<()> {
    use enigo::Keyboard;
    for ch in text.chars() {
        enigo
            .text(&ch.to_string())
            .map_err(|e| anyhow::anyhow!("text: {e}"))?;
        std::thread::sleep(Duration::from_millis(rng.gen_range(20..90)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lorem_cero_es_vacio() {
        assert_eq!(lorem(0), "");
    }

    #[test]
    fn lorem_n_frases_no_vacio() {
        let t = lorem(3);
        assert!(!t.is_empty());
        // 3 frases -> 2 espacios separadores entre frases (más los internos).
        assert!(t.contains("Lorem ipsum"));
    }

    #[test]
    fn lorem_cicla_sin_panic() {
        // n mayor que el nº de frases base no debe desbordar.
        let t = lorem(LOREM.len() + 3);
        assert!(!t.is_empty());
    }
}
