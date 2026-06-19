//! Navegación entre ventanas, de forma NO destructiva (nunca cierra ni minimiza).
//!
//! Dos técnicas, elegidas al azar en cada acción:
//!   1. `SetForegroundWindow` sobre una ventana top-level visible enumerada.
//!   2. Alt+Tab enviado por teclado (enigo).
//!
//! Todo el código Win32 vive en el submódulo `imp`, compilado solo en Windows.
//! En otras plataformas hay stubs para que el crate compile y se testee.

use anyhow::Result;
use log::{debug, warn};
use rand::seq::SliceRandom;
use rand::Rng;

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, POINT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowTextLengthW,
        GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow,
        SM_CXSCREEN, SM_CYSCREEN,
    };

    /// Una ventana candidata. Guardamos el HWND como `isize` (no como puntero
    /// crudo) para poder almacenarlo cómodamente en un `Vec`.
    pub struct Win {
        pub hwnd: isize,
        pub title: String,
    }

    /// Callback de `EnumWindows`: acumula ventanas visibles con título no vacío.
    /// `lparam` es un puntero a `Vec<Win>` que reconstruimos aquí.
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam as *mut Vec<Win>);
        if IsWindowVisible(hwnd) != 0 {
            let len = GetWindowTextLengthW(hwnd);
            if len > 0 {
                let mut buf = vec![0u16; (len + 1) as usize];
                let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
                let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
                if !title.trim().is_empty() {
                    list.push(Win {
                        hwnd: hwnd as isize,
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

    /// Lleva una ventana al frente. Windows puede rechazarlo (reglas de foreground);
    /// devolvemos el éxito para que el caller lo registre sin romperse.
    pub fn focus(hwnd: isize) -> bool {
        unsafe { SetForegroundWindow(hwnd as HWND) != 0 }
    }

    /// PID del proceso dueño de la ventana en foreground (0 si no hay).
    /// Lo usa `docs` para confirmar que va a teclear en SU propio Notepad.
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
        pub title: String,
    }
    pub fn enumerate() -> Vec<Win> {
        Vec::new()
    }
    pub fn focus(_hwnd: isize) -> bool {
        false
    }
    pub fn foreground_pid() -> u32 {
        0
    }
    pub fn cursor_pos() -> (i32, i32) {
        (0, 0)
    }
    pub fn screen_size() -> (i32, i32) {
        (1920, 1080)
    }
}

/// Reexports para que otros módulos consulten el SO sin conocer `imp`.
pub use imp::{cursor_pos, foreground_pid, screen_size};

/// Alterna el foco entre ventanas mezclando ambas técnicas al azar.
pub struct WindowNav {
    dry_run: bool,
}

impl WindowNav {
    pub fn new(dry_run: bool) -> Self {
        Self { dry_run }
    }

    /// Elige al azar entre Alt+Tab y SetForegroundWindow.
    pub fn switch<R: Rng>(&self, enigo: &mut enigo::Enigo, rng: &mut R) -> Result<()> {
        if rng.gen_bool(0.5) {
            self.alt_tab(enigo, rng)
        } else {
            self.set_foreground(rng)
        }
    }

    /// Enfoca una ventana visible al azar vía Win32.
    fn set_foreground<R: Rng>(&self, rng: &mut R) -> Result<()> {
        let ventanas = imp::enumerate();
        if ventanas.is_empty() {
            warn!("sin ventanas top-level visibles; omito SetForegroundWindow");
            return Ok(());
        }
        // `choose` no falla porque ya comprobamos que no está vacío.
        let w = ventanas.choose(rng).unwrap();
        if self.dry_run {
            debug!("[dry-run] SetForegroundWindow -> '{}'", w.title);
            return Ok(());
        }
        debug!("SetForegroundWindow -> '{}'", w.title);
        if !imp::focus(w.hwnd) {
            // No es fatal: Windows a veces deniega el cambio de foreground.
            warn!("SetForegroundWindow rechazado para '{}'", w.title);
        }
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
