//! Apertura de documentos de texto (Notepad), de forma inofensiva.
//!
//! Flujo: lanzar Notepad (documento NUEVO sin título) -> localizar NUESTRA
//! ventana por PID -> traerla al frente -> opcionalmente teclear lorem ipsum ->
//! cerrar matando NUESTRO proceso -> restaurar el foco previo.
//!
//! El cierre mata el proceso que NOSOTROS lanzamos (`child.kill()`): descarta el
//! contenido sin diálogo "¿Guardar?" y sin escribir ningún archivo a disco.
//! Nunca se abren ni modifican archivos existentes del usuario.
//!
//! Notepad de Windows 11 (instancia única con pestañas): cuando `notepad.exe` se
//! resuelve por *app execution alias*, el proceso que lanzamos es un launcher que
//! abre una pestaña en el Notepad ya existente y termina; nuestra `child` no
//! posee ninguna ventana. En ese caso NO podemos teclear ni cerrar sin tocar las
//! pestañas del usuario, así que lo detectamos (la ventana propia nunca aparece),
//! lo avisamos UNA vez y desactivamos la acción para no seguir abriendo pestañas.
//! Para evitarlo lanzamos primero el Notepad clásico de `System32`.

use std::cell::Cell;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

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

/// Capacidad detectada del Notepad disponible en esta máquina.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cap {
    /// Aún no sondeado.
    Unknown,
    /// Notepad clásico: nuestro proceso posee su ventana; controlable y seguro.
    Classic,
    /// Notepad de pestañas/instancia única: no controlable sin tocar al usuario.
    Unsupported,
}

/// Resultado de un intento de acción de documento (para métricas/logging).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DocOutcome {
    /// Se abrió y se tecleó texto.
    Typed,
    /// Se abrió (sin teclear) y se cerró.
    Opened,
    /// Se abrió pero se omitió el tecleo por seguridad (foreground ajeno).
    SkippedFg,
    /// Notepad no controlable: acción desactivada, no se hizo nada intrusivo.
    Unsupported,
}

/// Abre/cierra Notepad. `escribir_texto` activa el tecleo opcional.
pub struct Docs {
    dry_run: bool,
    escribir_texto: bool,
    /// Capacidad detectada (se memoriza entre llamadas; loop monohilo => `Cell`).
    cap: Cell<Cap>,
}

impl Docs {
    /// Crea el controlador de documentos.
    /// Con `dry_run = true` registra las acciones sin lanzar ningún proceso.
    /// Con `escribir_texto = true` teclea lorem ipsum antes de cerrar Notepad.
    pub fn new(dry_run: bool, escribir_texto: bool) -> Self {
        Self {
            dry_run,
            escribir_texto,
            cap: Cell::new(Cap::Unknown),
        }
    }

    /// `false` cuando ya se detectó que el Notepad no es controlable. El
    /// `Executor` lo consulta para dejar de elegir esta acción.
    pub fn disponible(&self) -> bool {
        self.cap.get() != Cap::Unsupported
    }

    /// Abre el Notepad clásico de System32, realiza la acción configurada
    /// (esperar / teclear) y lo cierra matando el proceso propio sin guardar.
    ///
    /// En la primera llamada detecta si el Notepad del sistema es controlable
    /// (proceso con ventana propia). Si es la variante de pestañas/instancia
    /// única, desactiva la acción para no abrir pestañas en el Notepad del
    /// usuario y devuelve [`DocOutcome::Unsupported`].
    pub fn open_notepad<R: Rng>(
        &self,
        enigo: &mut enigo::Enigo,
        rng: &mut R,
    ) -> Result<DocOutcome> {
        if self.dry_run {
            debug!(
                "[dry-run] abrir notepad{}",
                if self.escribir_texto {
                    " + teclear lorem + cerrar sin guardar"
                } else {
                    " + cerrar"
                }
            );
            return Ok(if self.escribir_texto {
                DocOutcome::Typed
            } else {
                DocOutcome::Opened
            });
        }

        // Ya sabemos que no es controlable: no relanzamos nada (evita pestañas).
        if self.cap.get() == Cap::Unsupported {
            return Ok(DocOutcome::Unsupported);
        }

        // Recordar foreground previo (para restaurarlo) y ventanas actuales (diff).
        let prev_fg = crate::windows::foreground_hwnd();
        let before = crate::windows::snapshot_hwnds();

        let mut child = spawn_notepad()?;
        let pid = child.id();
        debug!("notepad lanzado (pid={pid})");

        // Esperar a que NUESTRA ventana (misma PID) aparezca y esté lista.
        match wait_for_window(pid, Duration::from_millis(2500)) {
            Some(hwnd) => {
                self.cap.set(Cap::Classic);
                let outcome = self.operar_ventana(enigo, rng, pid, hwnd);

                // Cerrar = matar NUESTRO proceso: descarta sin diálogo ni disco.
                match child.kill() {
                    Ok(()) => {
                        let _ = child.wait();
                        debug!("notepad cerrado (pid={pid})");
                    }
                    Err(e) => warn!("no se pudo cerrar notepad (pid={pid}): {e}"),
                }

                restore_foreground(prev_fg);
                Ok(outcome)
            }
            None => {
                // Notepad de pestañas/instancia única: no controlable con seguridad.
                self.cap.set(Cap::Unsupported);
                warn!(
                    "Notepad de instancia única/pestañas detectado (el proceso lanzado pid={pid} no posee ventana propia); desactivo la acción de documentos para no abrir pestañas en tu Notepad. Usa --no-documentos para silenciar este aviso."
                );
                // Limpieza best-effort: cerrar SOLO ventanas de Notepad nuevas
                // (que no existían antes) — típicamente la que acabamos de abrir
                // si no había Notepad previo. Si se fusionó como pestaña, no hay
                // ventana nueva y no tocamos nada del usuario.
                for h in crate::windows::new_notepad_windows(&before) {
                    debug!("cierre best-effort de notepad nuevo (hwnd={h})");
                    crate::windows::close_window(h);
                }
                let _ = child.kill();
                let _ = child.wait();
                restore_foreground(prev_fg);
                Ok(DocOutcome::Unsupported)
            }
        }
    }

    /// Con la ventana propia ya localizada: enfocar, (opcional) teclear, pausar.
    fn operar_ventana<R: Rng>(
        &self,
        enigo: &mut enigo::Enigo,
        rng: &mut R,
        pid: u32,
        hwnd: isize,
    ) -> DocOutcome {
        // Traer nuestra ventana al frente de forma fiable antes de teclear.
        crate::windows::robust_focus(hwnd);
        std::thread::sleep(Duration::from_millis(rng.gen_range(150..350)));

        let outcome = if self.escribir_texto {
            // SEGURIDAD: teclear solo si el foreground es nuestro notepad.
            let fg = crate::windows::foreground_pid();
            if fg == pid {
                let texto = lorem(rng.gen_range(2..=4));
                debug!("tecleando {} caracteres en notepad", texto.len());
                if let Err(e) = type_humanlike(enigo, rng, &texto) {
                    warn!("fallo tecleando en notepad (continuo): {e}");
                }
                DocOutcome::Typed
            } else {
                warn!(
                    "el foreground (pid={fg}) no es nuestro notepad (pid={pid}); omito el tecleo por seguridad"
                );
                DocOutcome::SkippedFg
            }
        } else {
            DocOutcome::Opened
        };

        // Pequeña pausa de "lectura" antes de cerrar.
        std::thread::sleep(Duration::from_millis(rng.gen_range(400..900)));
        outcome
    }
}

/// Lanza el Notepad clásico de `System32` (proceso propio por ventana) y, si no
/// existe, cae a `notepad.exe` por PATH.
fn spawn_notepad() -> Result<Child> {
    let clasico = std::env::var("SystemRoot")
        .map(|r| format!("{r}\\System32\\notepad.exe"))
        .unwrap_or_else(|_| "C:\\Windows\\System32\\notepad.exe".to_string());

    Command::new(&clasico)
        .spawn()
        .or_else(|_| Command::new("notepad.exe").spawn())
        .context("no se pudo lanzar notepad.exe")
}

/// Sondea hasta `timeout` (en pasos de 100 ms) buscando una ventana cuyo dueño
/// sea `pid`. Devuelve su HWND o `None` si nunca aparece.
fn wait_for_window(pid: u32, timeout: Duration) -> Option<isize> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(h) = crate::windows::window_for_pid(pid) {
            return Some(h);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Devuelve el foco a la ventana que lo tenía antes de abrir Notepad.
fn restore_foreground(prev_fg: isize) {
    if prev_fg != 0 {
        crate::windows::robust_focus(prev_fg);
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

    #[test]
    fn docs_arranca_disponible() {
        let d = Docs::new(true, false);
        assert!(d.disponible());
    }
}
