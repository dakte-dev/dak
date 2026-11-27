//! Cerrojo de lanzadores de procesos hijos.
//!
//! Durante un relevo, entre quitar `FD_CLOEXEC` a los descriptores que hereda el demonio nuevo y el `execve` (o su
//! fallo, cuando se vuelve a ponerlo) un hijo lanzado por otro hilo heredaría los maestros de los PTY, los sockets de
//! escucha y el volcado. Cada lanzador (sondeos, editor...) toma este cerrojo en lectura mientras lanza; el relevo lo
//! toma en escritura durante todo ese tramo. Los paneles no hacen falta: se abren con el cerrojo de los paneles, que
//! el relevo ya tiene.

use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

static LANZAR: RwLock<()> = RwLock::new(());

/// Un lanzador lo toma mientras crea un hijo (la guardia se suelta al terminar de lanzar).
pub fn permitir_lanzar() -> RwLockReadGuard<'static, ()> {
    LANZAR.read().unwrap_or_else(|e| e.into_inner())
}

/// El relevo lo toma mientras los descriptores heredables no tienen `CLOEXEC`: nadie lanza hijos hasta soltarla.
pub fn detener_lanzamientos() -> RwLockWriteGuard<'static, ()> {
    LANZAR.write().unwrap_or_else(|e| e.into_inner())
}
