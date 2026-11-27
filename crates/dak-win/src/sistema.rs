//! Datos del sistema Windows: memoria privada de la ventana y desfase horario local.

#[repr(C)]
struct ContadoresMem {
    cb: u32,
    fallos_pagina: u32,
    pico_ws: usize,
    ws: usize,
    pico_paginada: usize,
    paginada: usize,
    pico_no_paginada: usize,
    no_paginada: usize,
    pagefile: usize,
    pico_pagefile: usize,
    privada: usize,
}

#[repr(C)]
struct ZonaHoraria {
    sesgo: i32,
    nombre_estandar: [u16; 32],
    fecha_estandar: [u16; 8],
    sesgo_estandar: i32,
    nombre_verano: [u16; 32],
    fecha_verano: [u16; 8],
    sesgo_verano: i32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32GetProcessMemoryInfo(proceso: isize, c: *mut ContadoresMem, cb: u32) -> i32;
    fn GetTimeZoneInformation(t: *mut ZonaHoraria) -> u32;
    fn GetModuleHandleW(nombre: *const u16) -> isize;
    fn GetProcessTimes(proceso: isize, creacion: *mut u64, salida: *mut u64, nucleo: *mut u64, usuario: *mut u64) -> i32;
}

/// Bytes privados del proceso en MB (lo que cuenta la meta de memoria); 0 si falla.
pub fn memoria_privada_mb() -> f32 {
    // SAFETY: estructura repr(C) inicializada a cero con su tamaño en `cb`; la API solo escribe en ella.
    unsafe {
        let mut c: ContadoresMem = std::mem::zeroed();
        c.cb = std::mem::size_of::<ContadoresMem>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) == 0 {
            return 0.0;
        }
        c.privada as f32 / (1024.0 * 1024.0)
    }
}

/// CPU acumulada del proceso (núcleo + usuario, todos sus hilos): mide también lo que gasta el renderizador por
/// software en sus hilos, que el reloj del hilo de la interfaz no ve. `Duration::ZERO` si falla.
pub fn cpu_del_proceso() -> std::time::Duration {
    let (mut creacion, mut salida, mut nucleo, mut usuario) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: `FILETIME` es dos u32 contiguos, igual que un u64 pequeño-endian; la API solo escribe en los cuatro.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut creacion, &mut salida, &mut nucleo, &mut usuario) };
    if ok == 0 {
        return std::time::Duration::ZERO;
    }
    crate::ritmo::duracion_de_filetime(nucleo.saturating_add(usuario))
}

/// Minutos que la hora local se adelanta a UTC (UTC+2 = 120).
pub fn desfase_tz_min() -> i32 {
    // SAFETY: igual que arriba; `ZonaHoraria` es repr(C) con el diseño de TIME_ZONE_INFORMATION.
    unsafe {
        let mut z: ZonaHoraria = std::mem::zeroed();
        let r = GetTimeZoneInformation(&mut z);
        let extra = match r {
            1 => z.sesgo_estandar,
            2 => z.sesgo_verano,
            _ => 0,
        };
        -(z.sesgo + extra)
    }
}

/// ¿Hay un módulo con este nombre cargado en el proceso?
fn modulo_cargado(nombre: &str) -> bool {
    let wide: Vec<u16> = nombre.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` termina en NUL y vive durante la llamada; la API solo lee la cadena.
    unsafe { GetModuleHandleW(wide.as_ptr()) != 0 }
}

/// Controladores de modo usuario de GPU que cargan Direct3D 11 cuando hay una GPU de verdad (NVIDIA, Intel, AMD).
const CONTROLADORES_GPU: &[&str] = &["nvwgf2umx.dll", "nvwgf2um.dll", "igd10iumd64.dll", "igd10iumd32.dll", "igdumdim64.dll", "igdumdim32.dll", "atidxx64.dll", "atidxx32.dll", "amdxx64.dll", "amdxc64.dll"];

/// ¿Está pintando Windows esta ventana por software (WARP)? `d3d10warp.dll` cargado y ningún controlador de GPU.
pub fn pintado_por_software() -> bool {
    crate::ritmo::es_software(modulo_cargado("d3d10warp.dll"), CONTROLADORES_GPU.iter().any(|m| modulo_cargado(m)))
}
