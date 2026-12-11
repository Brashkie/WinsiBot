// SPDX-License-Identifier: GPL-3.0-or-later
//! Archivos mapeados a memoria, de solo lectura, con la llamada del sistema
//! (`MapViewOfFile`, `mmap`): se cargan solo las páginas que se tocan, y el
//! sistema puede soltarlas cuando falte memoria. Lo usan las fuentes (font.rs)
//! y los modelos de imagen (nn/onnx.rs).

use std::path::Path;

/// Un archivo mapeado a memoria, de solo lectura.
pub struct Mapa {
    ptr: *const u8,
    largo: usize,
    #[cfg(windows)]
    vista: *mut std::ffi::c_void,
}

// SAFETY: el mapeo es de solo lectura y nadie lo modifica mientras vive.
unsafe impl Send for Mapa {}
unsafe impl Sync for Mapa {}

#[cfg(windows)]
mod so {
    use std::ffi::c_void;
    pub const PAGE_READONLY: u32 = 0x02;
    pub const FILE_MAP_READ: u32 = 0x04;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn CreateFileMappingW(
            archivo: *mut c_void,
            atributos: *mut c_void,
            proteccion: u32,
            tam_alto: u32,
            tam_bajo: u32,
            nombre: *const u16,
        ) -> *mut c_void;
        pub fn MapViewOfFile(
            mapeo: *mut c_void,
            acceso: u32,
            desde_alto: u32,
            desde_bajo: u32,
            bytes: usize,
        ) -> *mut c_void;
        pub fn UnmapViewOfFile(base: *const c_void) -> i32;
        pub fn CloseHandle(h: *mut c_void) -> i32;
    }
}

#[cfg(unix)]
mod so {
    use std::ffi::c_void;
    pub const PROT_READ: i32 = 1;
    pub const MAP_PRIVATE: i32 = 2;
    unsafe extern "C" {
        pub fn mmap(
            dir: *mut c_void,
            largo: usize,
            prot: i32,
            flags: i32,
            fd: i32,
            desde: i64,
        ) -> *mut c_void;
        pub fn munmap(dir: *mut c_void, largo: usize) -> i32;
    }
}

impl Mapa {
    pub fn abrir(ruta: &Path) -> Option<Mapa> {
        let archivo = std::fs::File::open(ruta).ok()?;
        let largo = usize::try_from(archivo.metadata().ok()?.len()).ok()?;
        if largo < 12 {
            return None;
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: el handle es del archivo abierto; el mapeo vive aparte
            // de él, así que se puede cerrar el handle del mapeo enseguida.
            unsafe {
                let mapeo = so::CreateFileMappingW(
                    archivo.as_raw_handle(),
                    std::ptr::null_mut(),
                    so::PAGE_READONLY,
                    0,
                    0,
                    std::ptr::null(),
                );
                if mapeo.is_null() {
                    return None;
                }
                let vista = so::MapViewOfFile(mapeo, so::FILE_MAP_READ, 0, 0, 0);
                so::CloseHandle(mapeo);
                if vista.is_null() {
                    return None;
                }
                Some(Mapa {
                    ptr: vista as *const u8,
                    largo,
                    vista,
                })
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            // SAFETY: mapeo privado de solo lectura de un archivo abierto.
            unsafe {
                let p = so::mmap(
                    std::ptr::null_mut(),
                    largo,
                    so::PROT_READ,
                    so::MAP_PRIVATE,
                    archivo.as_raw_fd(),
                    0,
                );
                if p.is_null() || p as isize == -1 {
                    return None;
                }
                Some(Mapa {
                    ptr: p as *const u8,
                    largo,
                })
            }
        }
    }

    pub fn bytes(&self) -> &[u8] {
        // SAFETY: `ptr` apunta a `largo` bytes mapeados mientras vive el Mapa.
        unsafe { std::slice::from_raw_parts(self.ptr, self.largo) }
    }
}

impl Drop for Mapa {
    fn drop(&mut self) {
        // SAFETY: se desmapea lo que se mapeó, una sola vez.
        #[cfg(windows)]
        unsafe {
            so::UnmapViewOfFile(self.vista);
        }
        #[cfg(unix)]
        unsafe {
            so::munmap(self.ptr as *mut _, self.largo);
        }
    }
}
