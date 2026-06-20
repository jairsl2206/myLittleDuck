//! Navegación inteligente entre ventanas, de forma NO destructiva: nunca cierra
//! ventanas del usuario y cualquier cambio de estado (minimizar/maximizar) se
//! revierte al estado original capturado antes del gesto.
//!
//! Gestos disponibles, elegidos de forma ponderada en cada acción:
//!   1. Foco: `SetForegroundWindow` (reforzado con `AttachThreadInput`) sobre una
//!      ventana top-level visible enumerada (excluyendo la nuestra).
//!   2. Alt+Tab enviado por teclado (enigo).
//!   3. Scroll: rueda del ratón con patrón de "lectura" (varias muescas y rebote).
//!   4. Minimizar→restaurar y maximizar→restaurar: transitorios; se restaura el
//!      `showCmd` previo con `GetWindowPlacement`, así no se altera el escritorio.
//!
//! Además expone utilidades que usa `docs` para localizar, enfocar y cerrar de
//! forma segura SU propia ventana de Notepad (por HWND/PID), y para restaurar el
//! foco previo después de actuar.
//!
//! Todo el código Win32 vive en el submódulo `imp`, compilado solo en Windows.
//! En otras plataformas hay stubs para que el crate compile y se testee.

use std::collections::HashSet;
use std::time::Duration;

use anyhow::Result;
use log::{debug, warn};
use rand::distributions::{Distribution, WeightedIndex};
use rand::seq::SliceRandom;
use rand::Rng;

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, POINT};
    use windows_sys::Win32::System::Threading::{
        AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
        GetWindowPlacement, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindow, SM_CXSCREEN, SM_CYSCREEN,
        SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNORMAL, WINDOWPLACEMENT, WM_CLOSE,
    };

    /// Una ventana candidata. Guardamos el HWND como `isize` (no como puntero
    /// crudo) para almacenarlo cómodamente en un `Vec` y comparar.
    pub struct Win {
        pub hwnd: isize,
        pub pid: u32,
        pub title: String,
    }

    /// Callback de `EnumWindows`: acumula ventanas visibles con título no vacío,
    /// incluyendo el PID dueño (para filtrar/buscar por proceso).
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam as *mut Vec<Win>);
        if IsWindowVisible(hwnd) != 0 {
            let len = GetWindowTextLengthW(hwnd);
            if len > 0 {
                let mut buf = vec![0u16; (len + 1) as usize];
                let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
                let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
                if !title.trim().is_empty() {
                    let mut pid: u32 = 0;
                    GetWindowThreadProcessId(hwnd, &mut pid);
                    list.push(Win {
                        hwnd: hwnd as isize,
                        pid,
                        title,
                    });
                }
            }
        }
        1 // TRUE: seguir enumerando
    }

    /// Devuelve todas las ventanas top-level visibles con título.
    pub fn enumerate() -> Vec<Win> {
        let mut list: Vec<Win> = Vec::new();
        unsafe {
            EnumWindows(Some(enum_proc), &mut list as *mut _ as LPARAM);
        }
        list
    }

    /// Lleva una ventana al frente sorteando el "foreground lock" de Windows.
    ///
    /// Windows deniega `SetForegroundWindow` a procesos en segundo plano (devuelve
    /// éxito pero solo parpadea la barra de tareas). El truco estándar es
    /// "engancharse" (`AttachThreadInput`) al hilo de la ventana en foreground y
    /// al de la ventana destino para compartir su cola de entrada, restaurarla si
    /// está minimizada, subirla y entonces enfocarla.
    pub fn robust_focus(hwnd: isize) -> bool {
        unsafe {
            let target = hwnd as HWND;
            if target.is_null() {
                return false;
            }
            let fg = GetForegroundWindow();
            ShowWindow(target, SW_RESTORE);

            let our_tid = GetCurrentThreadId();
            let target_tid = GetWindowThreadProcessId(target, std::ptr::null_mut());
            let fg_tid = if fg.is_null() {
                0
            } else {
                GetWindowThreadProcessId(fg, std::ptr::null_mut())
            };

            if fg_tid != 0 && fg_tid != our_tid {
                AttachThreadInput(our_tid, fg_tid, 1);
            }
            if target_tid != 0 && target_tid != our_tid && target_tid != fg_tid {
                AttachThreadInput(our_tid, target_tid, 1);
            }

            BringWindowToTop(target);
            let ok = SetForegroundWindow(target) != 0;

            if target_tid != 0 && target_tid != our_tid && target_tid != fg_tid {
                AttachThreadInput(our_tid, target_tid, 0);
            }
            if fg_tid != 0 && fg_tid != our_tid {
                AttachThreadInput(our_tid, fg_tid, 0);
            }
            ok
        }
    }

    /// Pide a una ventana que se cierre (WM_CLOSE). Es cooperativo y no fuerza:
    /// una ventana vacía de Notepad se cierra sin diálogo ni escritura a disco.
    pub fn close_window(hwnd: isize) {
        unsafe {
            let h = hwnd as HWND;
            if !h.is_null() {
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
        }
    }

    /// PID del proceso dueño de la ventana en foreground (0 si no hay).
    pub fn foreground_pid() -> u32 {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return 0;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            pid
        }
    }

    /// HWND (como `isize`) de la ventana en foreground; 0 si no hay.
    pub fn foreground_hwnd() -> isize {
        unsafe { GetForegroundWindow() as isize }
    }

    /// PID de NUESTRO propio proceso (para no enfocarnos a nosotros mismos).
    pub fn current_pid() -> u32 {
        unsafe { GetCurrentProcessId() }
    }

    /// `showCmd` actual de una ventana (normal/minimizada/maximizada), para poder
    /// restaurar su estado tras un gesto. Devuelve `SW_SHOWNORMAL` si falla, nunca
    /// 0 (`SW_HIDE`), de modo que restaurar jamás oculte la ventana del usuario.
    pub fn show_cmd(hwnd: isize) -> i32 {
        unsafe {
            let h = hwnd as HWND;
            if h.is_null() {
                return SW_SHOWNORMAL;
            }
            let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
            wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
            if GetWindowPlacement(h, &mut wp) != 0 {
                let c = wp.showCmd as i32;
                if c > 0 {
                    c
                } else {
                    SW_SHOWNORMAL
                }
            } else {
                SW_SHOWNORMAL
            }
        }
    }

    /// Minimiza una ventana (gesto transitorio; se restaura con `restore_to`).
    pub fn minimize(hwnd: isize) {
        unsafe {
            let h = hwnd as HWND;
            if !h.is_null() {
                ShowWindow(h, SW_MINIMIZE);
            }
        }
    }

    /// Maximiza una ventana (gesto transitorio; se restaura con `restore_to`).
    pub fn maximize(hwnd: isize) {
        unsafe {
            let h = hwnd as HWND;
            if !h.is_null() {
                ShowWindow(h, SW_MAXIMIZE);
            }
        }
    }

    /// Restaura una ventana al `showCmd` que tenía (capturado con `show_cmd`).
    /// Cualquier valor inválido se trata como `SW_SHOWNORMAL` por seguridad.
    pub fn restore_to(hwnd: isize, cmd: i32) {
        unsafe {
            let h = hwnd as HWND;
            if !h.is_null() {
                let c = if cmd > 0 { cmd } else { SW_SHOWNORMAL };
                ShowWindow(h, c);
            }
        }
    }

    /// Posición actual del cursor en píxeles.
    pub fn cursor_pos() -> (i32, i32) {
        unsafe {
            let mut p = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut p) != 0 {
                (p.x, p.y)
            } else {
                (0, 0)
            }
        }
    }

    /// Tamaño del monitor principal en píxeles.
    pub fn screen_size() -> (i32, i32) {
        unsafe {
            let w = GetSystemMetrics(SM_CXSCREEN);
            let h = GetSystemMetrics(SM_CYSCREEN);
            (w.max(1), h.max(1))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    //! Stubs para compilar/testear fuera de Windows. No hacen nada útil.
    #[allow(dead_code)]
    pub struct Win {
        pub hwnd: isize,
        pub pid: u32,
        pub title: String,
    }
    pub fn enumerate() -> Vec<Win> {
        Vec::new()
    }
    pub fn robust_focus(_hwnd: isize) -> bool {
        false
    }
    pub fn close_window(_hwnd: isize) {}
    pub fn foreground_pid() -> u32 {
        0
    }
    pub fn foreground_hwnd() -> isize {
        0
    }
    pub fn current_pid() -> u32 {
        0
    }
    pub fn show_cmd(_hwnd: isize) -> i32 {
        1
    }
    pub fn minimize(_hwnd: isize) {}
    pub fn maximize(_hwnd: isize) {}
    pub fn restore_to(_hwnd: isize, _cmd: i32) {}
    pub fn cursor_pos() -> (i32, i32) {
        (0, 0)
    }
    pub fn screen_size() -> (i32, i32) {
        (1920, 1080)
    }
}

/// Reexports para que otros módulos consulten el SO sin conocer `imp`.
pub use imp::{
    close_window, cursor_pos, foreground_hwnd, foreground_pid, robust_focus, screen_size,
};

/// HWND de la primera ventana visible con título cuyo dueño sea `pid` (o `None`).
/// `docs` lo usa para localizar SU propio Notepad recién lanzado.
pub fn window_for_pid(pid: u32) -> Option<isize> {
    imp::enumerate()
        .into_iter()
        .find(|w| w.pid == pid)
        .map(|w| w.hwnd)
}

/// Conjunto de HWNDs visibles con título en este instante (para diff posterior).
pub fn snapshot_hwnds() -> HashSet<isize> {
    imp::enumerate().into_iter().map(|w| w.hwnd).collect()
}

/// Ventanas que parecen Notepad y que NO existían en `before` (creadas por
/// nosotros). Se usa como limpieza best-effort cuando no podemos controlar el
/// Notepad por PID. El emparejamiento por título es por idioma (es/en).
pub fn new_notepad_windows(before: &HashSet<isize>) -> Vec<isize> {
    imp::enumerate()
        .into_iter()
        .filter(|w| !before.contains(&w.hwnd))
        .filter(|w| {
            let t = w.title.to_lowercase();
            t.contains("notepad") || t.contains("bloc de notas")
        })
        .map(|w| w.hwnd)
        .collect()
}

/// Gestos de navegación. Cada uno imita una interacción humana distinta; se
/// eligen de forma ponderada para variar el comportamiento y parecer natural.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Gesture {
    /// Traer una ventana al frente (SetForegroundWindow reforzado).
    Focus,
    /// Alt+Tab por teclado.
    AltTab,
    /// Rueda del ratón: leer hacia abajo y, a veces, volver arriba.
    Scroll,
    /// Minimizar una ventana y restaurarla a su estado previo.
    MinimizeRestore,
    /// Maximizar una ventana y restaurarla a su estado previo.
    MaximizeRestore,
}

/// Catálogo de gestos con su peso relativo. Los menos "intrusivos" (foco,
/// alt+tab, scroll) pesan más; minimizar/maximizar son transitorios y restauran
/// el estado, pero se usan con menos frecuencia.
const GESTURES: &[(Gesture, u32)] = &[
    (Gesture::Focus, 5),
    (Gesture::AltTab, 4),
    (Gesture::Scroll, 5),
    (Gesture::MinimizeRestore, 2),
    (Gesture::MaximizeRestore, 2),
];

/// Elige un gesto según los pesos (función pura sobre el RNG, testeable).
fn pick_gesture<R: Rng>(rng: &mut R) -> Gesture {
    let dist = WeightedIndex::new(GESTURES.iter().map(|(_, w)| *w))
        .expect("GESTURES no vacío y con pesos > 0");
    GESTURES[dist.sample(rng)].0
}

/// Navegación inteligente de ventanas: alterna entre varios gestos humanos de
/// forma no destructiva (los cambios de estado se restauran).
pub struct WindowNav {
    dry_run: bool,
}

impl WindowNav {
    /// Crea el navegador de ventanas. Con `dry_run = true` registra los
    /// gestos en el log sin enviar eventos reales al SO.
    pub fn new(dry_run: bool) -> Self {
        Self { dry_run }
    }

    /// Ejecuta un gesto elegido al azar (ponderado).
    pub fn switch<R: Rng>(&self, enigo: &mut enigo::Enigo, rng: &mut R) -> Result<()> {
        match pick_gesture(rng) {
            Gesture::Focus => self.focus_random(rng),
            Gesture::AltTab => self.alt_tab(enigo, rng),
            Gesture::Scroll => self.scroll(enigo, rng),
            Gesture::MinimizeRestore => self.minimize_restore(rng),
            Gesture::MaximizeRestore => self.maximize_restore(rng),
        }
    }

    /// Elige una ventana visible ajena (no nuestra) al azar. `None` si no hay.
    fn pick_window<R: Rng>(&self, rng: &mut R) -> Option<(isize, String)> {
        let propio = imp::current_pid();
        let ventanas: Vec<_> = imp::enumerate()
            .into_iter()
            .filter(|w| w.pid != propio)
            .collect();
        ventanas.choose(rng).map(|w| (w.hwnd, w.title.clone()))
    }

    /// Trae una ventana visible al azar al frente (excluye nuestra consola).
    fn focus_random<R: Rng>(&self, rng: &mut R) -> Result<()> {
        let Some((hwnd, title)) = self.pick_window(rng) else {
            warn!("sin ventanas top-level visibles (ajenas); omito foco");
            return Ok(());
        };
        if self.dry_run {
            debug!("[dry-run] foco -> '{title}'");
            return Ok(());
        }
        debug!("foco -> '{title}'");
        if !imp::robust_focus(hwnd) {
            // No es fatal: Windows a veces deniega el cambio de foreground.
            warn!("SetForegroundWindow rechazado para '{title}'");
        }
        Ok(())
    }

    /// Desplaza la rueda con un patrón de "lectura": varias muescas en una
    /// dirección coherente y, a veces, un pequeño rebote en sentido contrario.
    /// Actúa sobre la ventana bajo el cursor (como un usuario real).
    fn scroll<R: Rng>(&self, enigo: &mut enigo::Enigo, rng: &mut R) -> Result<()> {
        use enigo::{Axis, Mouse};
        let abajo = rng.gen_bool(0.7);
        let muescas = rng.gen_range(2..=6);
        let dir = if abajo { 1 } else { -1 };
        if self.dry_run {
            debug!("[dry-run] scroll {muescas} muescas {}", if abajo { "abajo" } else { "arriba" });
            return Ok(());
        }
        debug!("scroll {muescas} muescas {}", if abajo { "abajo" } else { "arriba" });
        for _ in 0..muescas {
            enigo
                .scroll(dir, Axis::Vertical)
                .map_err(|e| anyhow::anyhow!("scroll: {e}"))?;
            std::thread::sleep(Duration::from_millis(rng.gen_range(40..140)));
        }
        // Rebote ocasional hacia atrás (como releer algo).
        if rng.gen_bool(0.25) {
            std::thread::sleep(Duration::from_millis(rng.gen_range(200..500)));
            for _ in 0..rng.gen_range(1..=3) {
                enigo
                    .scroll(-dir, Axis::Vertical)
                    .map_err(|e| anyhow::anyhow!("scroll: {e}"))?;
                std::thread::sleep(Duration::from_millis(rng.gen_range(40..140)));
            }
        }
        Ok(())
    }

    /// Minimiza una ventana al azar y la restaura a su estado previo.
    fn minimize_restore<R: Rng>(&self, rng: &mut R) -> Result<()> {
        let Some((hwnd, title)) = self.pick_window(rng) else {
            return Ok(());
        };
        if self.dry_run {
            debug!("[dry-run] minimizar->restaurar '{title}'");
            return Ok(());
        }
        let prev = imp::show_cmd(hwnd);
        debug!("minimizar->restaurar '{title}'");
        imp::minimize(hwnd);
        std::thread::sleep(Duration::from_millis(rng.gen_range(500..1200)));
        imp::restore_to(hwnd, prev);
        Ok(())
    }

    /// Trae una ventana al frente, la maximiza y la restaura a su estado previo.
    fn maximize_restore<R: Rng>(&self, rng: &mut R) -> Result<()> {
        let Some((hwnd, title)) = self.pick_window(rng) else {
            return Ok(());
        };
        if self.dry_run {
            debug!("[dry-run] maximizar->restaurar '{title}'");
            return Ok(());
        }
        let prev = imp::show_cmd(hwnd);
        debug!("maximizar->restaurar '{title}'");
        imp::robust_focus(hwnd);
        imp::maximize(hwnd);
        std::thread::sleep(Duration::from_millis(rng.gen_range(600..1400)));
        imp::restore_to(hwnd, prev);
        Ok(())
    }

    /// Envía Alt+Tab (1-2 veces) por teclado.
    fn alt_tab<R: Rng>(&self, enigo: &mut enigo::Enigo, rng: &mut R) -> Result<()> {
        use enigo::{Direction, Key, Keyboard};
        if self.dry_run {
            debug!("[dry-run] Alt+Tab");
            return Ok(());
        }
        debug!("Alt+Tab");
        enigo
            .key(Key::Alt, Direction::Press)
            .map_err(|e| anyhow::anyhow!("alt press: {e}"))?;
        let tabs = rng.gen_range(1..=2);
        for _ in 0..tabs {
            enigo
                .key(Key::Tab, Direction::Click)
                .map_err(|e| anyhow::anyhow!("tab: {e}"))?;
            std::thread::sleep(std::time::Duration::from_millis(rng.gen_range(80..200)));
        }
        enigo
            .key(Key::Alt, Direction::Release)
            .map_err(|e| anyhow::anyhow!("alt release: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};
    use std::collections::HashSet;

    #[test]
    fn pick_gesture_es_determinista_con_seed() {
        let seq = |s: u64| {
            let mut rng = StdRng::seed_from_u64(s);
            (0..30).map(|_| pick_gesture(&mut rng)).collect::<Vec<_>>()
        };
        assert_eq!(seq(123), seq(123));
    }

    #[test]
    fn pick_gesture_cubre_todos_los_gestos() {
        // Con suficientes muestras deben aparecer los 5 gestos del catálogo.
        let mut rng = StdRng::seed_from_u64(7);
        let vistos: HashSet<_> = (0..500).map(|_| pick_gesture(&mut rng)).collect();
        assert_eq!(vistos.len(), GESTURES.len());
    }
}
