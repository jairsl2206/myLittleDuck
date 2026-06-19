//! Parsing de CLI (clap derive) y resolución a una `Config` validada.
//!
//! Aquí vive toda la lógica de configuración: argumentos, modos de agresividad
//! y sus parámetros. No toca el SO, así que es testeable en cualquier plataforma.

use clap::{Parser, ValueEnum};

/// Simulador de presencia / anti-inactividad para Windows.
#[derive(Parser, Debug, Clone)]
#[command(
    name = "duck",
    version,
    about = "Simula actividad humana (mouse, ventanas, Notepad) para evitar la inactividad. No daña archivos."
)]
pub struct Cli {
    /// Duración total de la sesión, en segundos (requerido).
    #[arg(short = 't', long = "tiempo")]
    pub tiempo: u64,

    /// Pausa mínima entre acciones, en segundos.
    #[arg(long = "intervalo-min", default_value_t = 5)]
    pub intervalo_min: u64,

    /// Pausa máxima entre acciones, en segundos.
    #[arg(long = "intervalo-max", default_value_t = 30)]
    pub intervalo_max: u64,

    /// Frecuencia / agresividad de las acciones.
    #[arg(long = "modo", value_enum, default_value_t = Modo::Normal)]
    pub modo: Modo,

    /// Desactiva la navegación entre ventanas.
    #[arg(long = "no-ventanas", default_value_t = false)]
    pub no_ventanas: bool,

    /// Desactiva la apertura de documentos (Notepad).
    #[arg(long = "no-documentos", default_value_t = false)]
    pub no_documentos: bool,

    /// Teclea lorem ipsum en Notepad (opt-in). Sin este flag solo se abre y se cierra.
    #[arg(long = "escribir-texto", default_value_t = false)]
    pub escribir_texto: bool,

    /// Semilla para reproducibilidad. Sin ella, aleatoriedad por entropía del SO.
    #[arg(long = "seed")]
    pub seed: Option<u64>,

    /// Registra cada acción sin ejecutar input real (mouse/teclado/ventanas).
    #[arg(long = "dry-run", default_value_t = false)]
    pub dry_run: bool,
}

/// Modo de agresividad. Controla pesos de acciones y escala de los intervalos.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modo {
    Suave,
    Normal,
    Intenso,
}

/// Parámetros derivados de cada modo.
#[derive(Debug, Clone, Copy)]
pub struct ModeParams {
    /// Multiplicador del intervalo base entre acciones (>1 más lento, <1 más rápido).
    pub escala_intervalo: f64,
    pub peso_mouse: u32,
    pub peso_ventana: u32,
    pub peso_doc: u32,
    /// Rango de movimientos de cursor por cada "acción de mouse".
    pub movs_min: u32,
    pub movs_max: u32,
}

impl Modo {
    pub fn params(self) -> ModeParams {
        match self {
            // Suave: pausas largas, casi todo mouse, poca intrusión.
            Modo::Suave => ModeParams {
                escala_intervalo: 1.6,
                peso_mouse: 8,
                peso_ventana: 2,
                peso_doc: 1,
                movs_min: 1,
                movs_max: 2,
            },
            // Normal: equilibrado.
            Modo::Normal => ModeParams {
                escala_intervalo: 1.0,
                peso_mouse: 6,
                peso_ventana: 3,
                peso_doc: 2,
                movs_min: 1,
                movs_max: 3,
            },
            // Intenso: pausas cortas, más cambios de ventana y documentos.
            Modo::Intenso => ModeParams {
                escala_intervalo: 0.5,
                peso_mouse: 5,
                peso_ventana: 4,
                peso_doc: 3,
                movs_min: 2,
                movs_max: 5,
            },
        }
    }
}

/// Configuración ya validada y lista para usar por el runtime.
#[derive(Debug, Clone)]
pub struct Config {
    pub tiempo: u64,
    pub intervalo_min: u64,
    pub intervalo_max: u64,
    pub modo: Modo,
    pub params: ModeParams,
    pub no_ventanas: bool,
    pub no_documentos: bool,
    pub escribir_texto: bool,
    pub seed: Option<u64>,
    pub dry_run: bool,
}

impl Config {
    /// Valida los argumentos y resuelve los parámetros del modo.
    pub fn from_cli(cli: Cli) -> anyhow::Result<Self> {
        if cli.tiempo == 0 {
            anyhow::bail!("--tiempo debe ser mayor que 0");
        }
        if cli.intervalo_min > cli.intervalo_max {
            anyhow::bail!(
                "--intervalo-min ({}) no puede ser mayor que --intervalo-max ({})",
                cli.intervalo_min,
                cli.intervalo_max
            );
        }
        Ok(Config {
            tiempo: cli.tiempo,
            intervalo_min: cli.intervalo_min,
            intervalo_max: cli.intervalo_max,
            modo: cli.modo,
            params: cli.modo.params(),
            no_ventanas: cli.no_ventanas,
            no_documentos: cli.no_documentos,
            escribir_texto: cli.escribir_texto,
            seed: cli.seed,
            dry_run: cli.dry_run,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_cli() -> Cli {
        Cli {
            tiempo: 60,
            intervalo_min: 5,
            intervalo_max: 30,
            modo: Modo::Normal,
            no_ventanas: false,
            no_documentos: false,
            escribir_texto: false,
            seed: None,
            dry_run: false,
        }
    }

    #[test]
    fn rechaza_tiempo_cero() {
        let mut c = base_cli();
        c.tiempo = 0;
        assert!(Config::from_cli(c).is_err());
    }

    #[test]
    fn rechaza_min_mayor_que_max() {
        let mut c = base_cli();
        c.intervalo_min = 40;
        c.intervalo_max = 30;
        assert!(Config::from_cli(c).is_err());
    }

    #[test]
    fn acepta_config_valida() {
        assert!(Config::from_cli(base_cli()).is_ok());
    }

    #[test]
    fn los_modos_difieren_en_escala() {
        let s = Modo::Suave.params().escala_intervalo;
        let n = Modo::Normal.params().escala_intervalo;
        let i = Modo::Intenso.params().escala_intervalo;
        assert!(s > n && n > i, "suave debe ser más lento que intenso");
    }
}
